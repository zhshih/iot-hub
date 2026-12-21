use super::error::ApiError;
use crate::{
    api::response::{ApiResponse, HandlerResult},
    auth::extractor::{AuthUser, WsAuthUser},
    domain::ids::DeviceId,
    dto::reading::{
        GetPaginatedReadingResponse, GetReadingResponse, PostReadingResponse, ReadingRequest,
    },
    error::{AppError, ValidationError},
    repository::reading_repo::ReadingCursor,
    service::{device_service::DeviceService, reading_service::ReadingService},
    {app_state::AppState, domain::reading::Reading},
};
use axum::{
    Json,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use serde::Deserialize;
use tokio::sync::broadcast;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Debug, Deserialize, IntoParams)]
pub struct ReadingQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Opaque `next_cursor` from a previous page.
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> OneOrMany<T> {
    pub fn into_vec(self) -> Vec<T> {
        match self {
            OneOrMany::One(t) => vec![t],
            OneOrMany::Many(v) => v,
        }
    }
}

/// Encodes the cursor as base64url so clients treat it as opaque rather than
/// building or parsing it. The timestamp keeps microsecond (Postgres) precision.
fn encode_cursor(cursor: &ReadingCursor) -> String {
    let raw = format!(
        "{}|{}",
        cursor
            .arrived_timestamp
            .to_rfc3339_opts(SecondsFormat::Micros, true),
        cursor.id
    );
    URL_SAFE_NO_PAD.encode(raw)
}

fn decode_cursor(token: &str) -> Result<ReadingCursor, AppError> {
    let invalid =
        || AppError::ValidationError(ValidationError::InvalidInput("Invalid cursor".into()));

    let bytes = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid())?;
    let raw = String::from_utf8(bytes).map_err(|_| invalid())?;
    let (ts, id) = raw.split_once('|').ok_or_else(invalid)?;

    Ok(ReadingCursor {
        arrived_timestamp: DateTime::parse_from_rfc3339(ts)
            .map_err(|_| invalid())?
            .with_timezone(&Utc),
        id: id.parse().map_err(|_| invalid())?,
    })
}

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(post_readings, get_readings))
        .routes(routes!(get_latest_readings))
}

#[utoipa::path(
    post,
    path = "/{device_id}/readings",
    params(("device_id" = DeviceId, Path, description = "Device id")),
    request_body = OneOrMany<ReadingRequest>,
    responses(
        (status = 200, description = "Reading(s) stored", body = ApiResponse<PostReadingResponse>),
        (status = 404, description = "Device not found, or not owned by the caller"),
    ),
    description = "Requires a Bearer JWT. Accepts either a single reading object or an array of readings.",
    tag = "readings",
)]
pub(crate) async fn post_readings(
    State(state): State<AppState>,
    Path(id): Path<DeviceId>,
    AuthUser(claims): AuthUser,
    Json(payload): Json<OneOrMany<ReadingRequest>>,
) -> HandlerResult<PostReadingResponse> {
    let requester_id = claims.user_id()?;
    let device_service = DeviceService::new(state.db_pool.clone());
    device_service.get_device(id, requester_id).await?;

    let service = ReadingService::new(state.db_pool.clone());
    let requests = payload.into_vec();

    let readings: Vec<Reading> = requests
        .into_iter()
        .map(|req| Reading::from_request(req, id))
        .collect();

    let result = service.post_readings(id, readings.clone()).await?;

    for reading in &readings {
        // No subscribers is not an error -- the dashboard is just an optional viewer.
        let _ = state.readings_tx.send(reading.clone());
    }

    Ok(Json(ApiResponse::success(PostReadingResponse {
        inserted: result.inserted,
        device_id: result.device_id,
        created_at: result.created_at,
    })))
}

#[utoipa::path(
    get,
    path = "/{device_id}/readings",
    params(("device_id" = DeviceId, Path, description = "Device id"), ReadingQuery),
    responses(
        (status = 200, description = "Readings for the device, optionally filtered/paginated", body = ApiResponse<GetPaginatedReadingResponse>),
        (status = 400, description = "Malformed cursor"),
        (status = 404, description = "Device not found, or not owned by the caller"),
    ),
    description = "Requires a Bearer JWT.",
    tag = "readings",
)]
pub(crate) async fn get_readings(
    State(state): State<AppState>,
    Path(device_id): Path<DeviceId>,
    Query(params): Query<ReadingQuery>,
    AuthUser(claims): AuthUser,
) -> HandlerResult<GetPaginatedReadingResponse> {
    let requester_id = claims.user_id()?;
    let device_service = DeviceService::new(state.db_pool.clone());
    device_service.get_device(device_id, requester_id).await?;

    let service = ReadingService::new(state.db_pool.clone());

    let from = params.from.and_then(|ts| Utc.timestamp_opt(ts, 0).single());
    let to = params.to.and_then(|ts| Utc.timestamp_opt(ts, 0).single());
    let cursor = params.cursor.as_deref().map(decode_cursor).transpose()?;

    let result = service
        .get_readings_filtered_paginated(device_id, from, to, cursor, params.limit)
        .await?;

    Ok(Json(ApiResponse::success(GetPaginatedReadingResponse {
        device_id,
        readings: result.data,
        next_cursor: result.next_cursor.as_ref().map(encode_cursor),
        has_more: result.has_more,
    })))
}

#[utoipa::path(
    get,
    path = "/{device_id}/readings/latest",
    params(("device_id" = DeviceId, Path, description = "Device id")),
    responses(
        (status = 200, description = "Most recent reading for the device", body = ApiResponse<GetReadingResponse>),
        (status = 404, description = "Device not found (or not owned), or no readings exist yet"),
    ),
    description = "Requires a Bearer JWT.",
    tag = "readings",
)]
pub(crate) async fn get_latest_readings(
    State(state): State<AppState>,
    Path(device_id): Path<DeviceId>,
    AuthUser(claims): AuthUser,
) -> HandlerResult<GetReadingResponse> {
    let requester_id = claims.user_id()?;
    let device_service = DeviceService::new(state.db_pool.clone());
    device_service.get_device(device_id, requester_id).await?;

    let service = ReadingService::new(state.db_pool.clone());
    let result = service
        .get_readings_filtered_paginated(device_id, None, None, None, Some(1))
        .await?;

    let reading =
        result.data.into_iter().next().ok_or_else(|| {
            ApiError::NotFound(format!("No readings found for device {}", device_id))
        })?;

    Ok(Json(ApiResponse::success(GetReadingResponse {
        device_id,
        readings: vec![reading],
    })))
}

// utoipa can't model a WS upgrade, so this is a plain axum route in
// create_app (like /metrics), not part of the routes!/OpenApiRouter set.
pub(crate) async fn ws_reading_stream(
    State(state): State<AppState>,
    Path(device_id): Path<DeviceId>,
    WsAuthUser(claims): WsAuthUser,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let requester_id = claims.user_id()?;
    let device_service = DeviceService::new(state.db_pool.clone());
    device_service.get_device(device_id, requester_id).await?;

    let rx = state.readings_tx.subscribe();
    Ok(ws.on_upgrade(move |socket| handle_socket(socket, rx, device_id)))
}

async fn handle_socket(
    mut socket: WebSocket,
    mut rx: broadcast::Receiver<Reading>,
    device_id: DeviceId,
) {
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(reading) if reading.device_id == device_id => {
                    let Ok(payload) = serde_json::to_string(&reading) else { continue };
                    if socket.send(Message::Text(payload.into())).await.is_err() {
                        break;
                    }
                }
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, %device_id, "WS reading stream lagged, skipping missed messages");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trips_with_microsecond_precision() {
        let cursor = ReadingCursor {
            arrived_timestamp: DateTime::parse_from_rfc3339("2026-01-01T00:00:10.500123Z")
                .unwrap()
                .with_timezone(&Utc),
            id: uuid::Uuid::new_v4(),
        };

        assert_eq!(decode_cursor(&encode_cursor(&cursor)).unwrap(), cursor);
    }

    #[test]
    fn malformed_cursor_is_rejected() {
        for token in [
            "",
            "not base64!",
            "MTIz",
            &URL_SAFE_NO_PAD.encode("bad|not-a-uuid"),
        ] {
            assert!(matches!(
                decode_cursor(token),
                Err(AppError::ValidationError(ValidationError::InvalidInput(_)))
            ));
        }
    }
}
