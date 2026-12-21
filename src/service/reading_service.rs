use crate::{
    domain::ids::DeviceId,
    domain::reading::Reading,
    error::AppError,
    repository::reading_repo::{ReadingCursor, ReadingRepository},
    truncate_to_seconds,
};
use chrono::{DateTime, Utc};

pub struct ReadingService<R: ReadingRepository> {
    repo: R,
}

pub struct PostResult {
    pub inserted: u64,
    pub device_id: Option<DeviceId>,
    pub created_at: Option<DateTime<Utc>>,
}

impl<R: ReadingRepository> ReadingService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn post_readings(
        &self,
        device_id: DeviceId,
        readings: Vec<Reading>,
    ) -> Result<PostResult, AppError> {
        if device_id == DeviceId::nil() {
            return Err(AppError::MissingArgument(
                "Device ID is required".to_string(),
            ));
        }

        let (count, created_at) = self.repo.insert_readings(device_id, &readings).await?;

        Ok(PostResult {
            inserted: count,
            device_id: Some(device_id),
            created_at: Some(created_at),
        })
    }

    pub async fn get_readings_filtered_paginated(
        &self,
        device_id: DeviceId,
        from: Option<chrono::DateTime<chrono::Utc>>,
        to: Option<chrono::DateTime<chrono::Utc>>,
        cursor: Option<ReadingCursor>,
        limit: Option<usize>,
    ) -> Result<crate::repository::reading_repo::PaginatedResult<Reading>, AppError> {
        let from = from.map(truncate_to_seconds);
        let to = to.map(truncate_to_seconds);
        // The cursor is deliberately not truncated: it must keep the stored
        // sub-second precision, or rows earlier in the same second get skipped.
        self.repo
            .get_readings_filtered_paginated(device_id, from, to, cursor, limit)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::ids::DeviceId,
        domain::reading::{Reading, ReadingType},
        error::AppError,
        repository::reading_repo::{PaginatedResult, ReadingCursor},
    };
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use mockall::mock;

    mock! {
        pub ReadingRepository {}

        #[async_trait]
        impl ReadingRepository for ReadingRepository {
            async fn insert_reading(&self, device_id: DeviceId,reading: &Reading) -> Result<(), AppError>;
            async fn insert_readings(&self, device_id: DeviceId,readings: &[Reading]) -> Result<(u64, DateTime<Utc>), AppError>;
            async fn get_readings_filtered_paginated(
                &self,
                device_id: DeviceId,
                from: Option<DateTime<Utc>>,
                to: Option<DateTime<Utc>>,
                cursor: Option<ReadingCursor>,
                limit: Option<usize>,
            ) -> Result<PaginatedResult<Reading>, AppError>;
        }
    }

    fn make_test_reading(device_id: DeviceId) -> Reading {
        Reading {
            device_id,
            arrived_timestamp: Utc::now(),
            processed_timestamp: Utc::now(),
            reading_type: ReadingType::Temperature,
            value: 42.0,
        }
    }

    #[tokio::test]
    async fn test_post_readings_success() {
        let mut mock_repo = MockReadingRepository::new();
        let device_id = DeviceId::new();
        let readings = vec![make_test_reading(device_id), make_test_reading(device_id)];

        mock_repo
            .expect_insert_readings()
            .returning(|_device_id, _readings| Ok((1, Utc::now())));

        let service = ReadingService::new(mock_repo);
        let result = service.post_readings(device_id, readings).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_post_readings_bad_request() {
        let mock_repo = MockReadingRepository::new();
        let service = ReadingService::new(mock_repo);

        let device_id = DeviceId::nil();
        let readings = vec![make_test_reading(device_id)];

        let result = service.post_readings(device_id, readings).await;
        assert!(matches!(result, Err(AppError::MissingArgument(_))));
    }

    #[tokio::test]
    async fn test_get_readings_filtered_paginated_success() {
        let mut mock_repo = MockReadingRepository::new();
        let device_id = DeviceId::new();

        let r1 = make_test_reading(device_id);
        let r2 = make_test_reading(device_id);

        let r2_cursor = ReadingCursor {
            arrived_timestamp: r2.arrived_timestamp,
            id: uuid::Uuid::new_v4(),
        };

        let expected_result = PaginatedResult {
            data: vec![r1.clone(), r2.clone()],
            has_more: false,
            next_cursor: Some(r2_cursor),
        };

        mock_repo
            .expect_get_readings_filtered_paginated()
            .return_once(move |_, _, _, _, _| Ok(expected_result.clone()));

        let service = ReadingService::new(mock_repo);

        let result = service
            .get_readings_filtered_paginated(device_id, None, None, None, Some(2))
            .await
            .unwrap();

        assert_eq!(result.data.len(), 2);
        assert!(!result.has_more);
        assert_eq!(result.next_cursor, Some(r2_cursor));
    }

    #[tokio::test]
    async fn test_get_readings_filtered_paginated_keeps_cursor_precision() {
        let mut mock_repo = MockReadingRepository::new();
        let device_id = DeviceId::new();

        let cursor = ReadingCursor {
            arrived_timestamp: DateTime::parse_from_rfc3339("2026-01-01T00:00:10.500123Z")
                .unwrap()
                .with_timezone(&Utc),
            id: uuid::Uuid::new_v4(),
        };

        mock_repo
            .expect_get_readings_filtered_paginated()
            .withf(move |_, _, _, c, _| *c == Some(cursor))
            .return_once(|_, _, _, _, _| {
                Ok(PaginatedResult {
                    data: vec![],
                    has_more: false,
                    next_cursor: None,
                })
            });

        let service = ReadingService::new(mock_repo);

        service
            .get_readings_filtered_paginated(device_id, None, None, Some(cursor), Some(5))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_get_readings_filtered_paginated_returns_empty_result() {
        let mut mock_repo = MockReadingRepository::new();
        let device_id = DeviceId::new();

        let empty_result = PaginatedResult {
            data: vec![],
            has_more: false,
            next_cursor: None,
        };

        mock_repo
            .expect_get_readings_filtered_paginated()
            .return_once(move |_, _, _, _, _| Ok(empty_result));

        let service = ReadingService::new(mock_repo);

        let result = service
            .get_readings_filtered_paginated(device_id, None, None, None, Some(5))
            .await
            .unwrap();

        assert!(result.data.is_empty());
        assert!(!result.has_more);
    }
}
