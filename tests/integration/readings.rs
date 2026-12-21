use crate::common::{TEST_DATABASE_URL, TestApp, seed_device, send_json};
use axum::http::StatusCode;
use iot_hub::api::readings::routes;
use iot_hub::auth::extractor::DEFAULT_MOCK_USER_ID;
use iot_hub::domain::ids::{DeviceId, UserId};
use serde_json::json;
use serial_test::serial;
use sqlx::PgPool;
use std::str::FromStr;

const READINGS_TABLE: &str = "readings";

/// Readings endpoints now require the device to exist and be owned by the
/// caller. These tests authenticate as mock-auth's default identity (no
/// x-mock-user header), so seed each test's device under that same id.
async fn seed_default_owned_device(device_id: DeviceId) {
    let pool = PgPool::connect(TEST_DATABASE_URL)
        .await
        .expect("failed to connect to test database");
    let owner_id = UserId::from_str(DEFAULT_MOCK_USER_ID).unwrap();
    seed_device(&pool, device_id, owner_id).await;
}

#[tokio::test]
#[serial]
async fn test_post_reading_single() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;
    let reading = json!({
        "arrived_timestamp": chrono::Utc::now().to_rfc3339(),
        "reading_type": "Voltage",
        "value": 51.5,
    });

    let (status, json) = send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(reading),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "success");
}

#[tokio::test]
#[serial]
async fn test_post_readings_bulk() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;

    let readings = json!([
        {
            "arrived_timestamp": chrono::Utc::now(),
            "reading_type": "Temperature",
            "value": 23.5,
        },
        {
            "arrived_timestamp": chrono::Utc::now() + chrono::Duration::seconds(10),
            "reading_type": "Temperature",
            "value": 29.0,
        }
    ]);

    let (status, json) = send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(readings),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "success");
    assert_eq!(json["data"]["inserted"].as_u64().unwrap(), 2);
    assert_eq!(json["data"]["inserted"].as_u64().unwrap(), 2);
    assert_eq!(
        json["data"]["device_id"].as_str().unwrap(),
        device_id.to_string()
    );
    assert!(json["data"]["created_at"].is_string())
}

#[tokio::test]
#[serial]
async fn test_get_readings_with_query() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;
    let now = chrono::Utc::now();

    for i in 0..3 {
        let reading = json!({
            "arrived_timestamp": now + chrono::Duration::seconds(i),
            "reading_type": "Temperature",
            "value": 20.0 + i as f64,
        });

        send_json(
            test_app.app(),
            "POST",
            &format!("/{}/readings", device_id),
            Some(reading),
        )
        .await;
    }

    let from_ts = (now - chrono::Duration::minutes(1)).timestamp();
    let to_ts = (now + chrono::Duration::minutes(1)).timestamp();

    let (status, json) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!(
            "/{}/readings?from={}&to={}&limit=2",
            device_id, from_ts, to_ts
        ),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "success");

    let readings = json["data"]["readings"].as_array().unwrap();
    assert_eq!(readings.len(), 2);
    assert!(json["data"]["has_more"].as_bool().unwrap());
    assert!(json["data"]["next_cursor"].is_string());
}

#[tokio::test]
#[serial]
async fn test_get_latest_reading() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;
    let now = chrono::Utc::now();

    let reading = json!({
        "arrived_timestamp": now,
        "reading_type": "Voltage",
        "value": 51.5,
    });

    send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(reading),
    )
    .await;

    let (status, json) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings/latest", device_id),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "success");

    let readings = json["data"]["readings"].as_array().unwrap();
    assert_eq!(readings.len(), 1);
    assert_eq!(
        json["data"]["device_id"].as_str().unwrap(),
        device_id.to_string()
    );
}

#[tokio::test]
#[serial]
async fn test_get_readings_in_range() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;
    let now = chrono::Utc::now();

    let reading = json!({
        "arrived_timestamp": now,
        "reading_type": "Voltage",
        "value": 51.5,
    });

    send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(reading),
    )
    .await;

    let from_ts = (now - chrono::Duration::minutes(1)).timestamp();
    let to_ts = (now + chrono::Duration::minutes(1)).timestamp();

    let uri = format!("/{}/readings?from={}&to={}", device_id, from_ts, to_ts);
    println!("URI: {}", uri);

    let (status, json) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings?from={}&to={}", device_id, from_ts, to_ts),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["status"], "success");

    let readings = json["data"]["readings"].as_array().unwrap();
    assert_eq!(readings.len(), 1);

    assert_eq!(
        json["data"]["device_id"].as_str().unwrap(),
        device_id.to_string()
    );
}

#[tokio::test]
#[serial]
async fn test_get_readings_pagination_multiple_pages() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;

    for i in 0..5 {
        let ts = chrono::Utc::now() + chrono::Duration::seconds(i as i64);
        println!("Posting reading with timestamp: {}", ts);
        let reading = json!({
            "arrived_timestamp": ts,
            "reading_type": "Temperature",
            "value": 20.0 + i as f64,
        });

        send_json(
            test_app.app(),
            "POST",
            &format!("/{}/readings", device_id),
            Some(reading),
        )
        .await;
    }

    let (status, json) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings?limit=2", device_id),
        None,
    )
    .await;
    println!("First page JSON: {}", json);

    assert_eq!(status, StatusCode::OK);

    let readings = json["data"]["readings"].as_array().unwrap();
    assert_eq!(readings.len(), 2);
    assert!(json["data"]["has_more"].as_bool().unwrap());

    let next_cursor = json["data"]["next_cursor"].as_str().unwrap();
    println!("Next cursor: {}", next_cursor);

    let (status2, json2) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings?limit=2&cursor={}", device_id, next_cursor),
        None,
    )
    .await;

    assert_eq!(status2, StatusCode::OK);

    let readings2 = json2["data"]["readings"].as_array().unwrap();
    assert_eq!(readings2.len(), 2);
    assert!(json2["data"]["has_more"].as_bool().unwrap());

    let last_cursor = json2["data"]["next_cursor"].as_str().unwrap();
    let (_, json3) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings?limit=2&cursor={}", device_id, last_cursor),
        None,
    )
    .await;

    let readings3 = json3["data"]["readings"].as_array().unwrap();
    assert_eq!(readings3.len(), 1);
    assert!(!json3["data"]["has_more"].as_bool().unwrap());
}

/// Walks every page via `next_cursor` and returns each reading's `value`, in page order.
async fn collect_all_pages(test_app: &TestApp, device_id: DeviceId, limit: usize) -> Vec<f64> {
    let mut values = Vec::new();
    let mut cursor: Option<String> = None;

    loop {
        let uri = match &cursor {
            Some(c) => format!("/{}/readings?limit={}&cursor={}", device_id, limit, c),
            None => format!("/{}/readings?limit={}", device_id, limit),
        };
        let (status, json) = send_json::<()>(test_app.app(), "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);

        for r in json["data"]["readings"].as_array().unwrap() {
            values.push(r["value"].as_f64().unwrap());
        }

        if !json["data"]["has_more"].as_bool().unwrap() {
            return values;
        }
        cursor = Some(json["data"]["next_cursor"].as_str().unwrap().to_string());
    }
}

fn assert_same_values(mut got: Vec<f64>, expected_count: usize) {
    got.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let expected: Vec<f64> = (0..expected_count).map(|i| i as f64).collect();
    assert_eq!(got, expected, "pagination lost or duplicated readings");
}

#[tokio::test]
#[serial]
async fn test_get_readings_pagination_identical_timestamps_across_pages() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;

    // One batch, every reading sharing the exact same timestamp.
    let ts = chrono::Utc::now();
    let readings: Vec<_> = (0..7)
        .map(|i| json!({ "arrived_timestamp": ts, "reading_type": "Temperature", "value": i as f64 }))
        .collect();
    let (status, _) = send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(json!(readings)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let values = collect_all_pages(&test_app, device_id, 3).await;
    assert_same_values(values, 7);
}

#[tokio::test]
#[serial]
async fn test_get_readings_pagination_distinct_timestamps_within_one_second() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;

    // Unique timestamps, but all inside the same wall-clock second.
    let base = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:10Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let readings: Vec<_> = (0..5)
        .map(|i| {
            json!({
                "arrived_timestamp": base + chrono::Duration::milliseconds(100 + 200 * i),
                "reading_type": "Temperature",
                "value": i as f64,
            })
        })
        .collect();
    let (status, _) = send_json(
        test_app.app(),
        "POST",
        &format!("/{}/readings", device_id),
        Some(json!(readings)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let values = collect_all_pages(&test_app, device_id, 1).await;
    // Newest first: descending timestamps map to descending values here.
    assert_eq!(values, vec![4.0, 3.0, 2.0, 1.0, 0.0]);
}

#[tokio::test]
#[serial]
async fn test_get_readings_rejects_malformed_cursor() {
    let test_app = TestApp::new(READINGS_TABLE, routes()).await;
    let device_id = DeviceId::new();
    seed_default_owned_device(device_id).await;

    let (status, _) = send_json::<()>(
        test_app.app(),
        "GET",
        &format!("/{}/readings?cursor=not-a-cursor", device_id),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}
