use chrono::SecondsFormat;
use serde::Deserialize;
use serde_json::json;
use vertebrae_core::NotificationId;
use vertebrae_core::error::{ServiceError, ServiceResult};
use vertebrae_core::notification_service::{
    NOTIFICATION_BATCH_MAX, Notification, NotificationPage, NotificationPageQuery,
    NotificationSeverity, validate_notification_message,
};

use crate::client::{GraphqlClient, Vars};
use crate::queries::notifications;

#[derive(Debug, Deserialize)]
struct NotificationPageResponse {
    notifications: Vec<Notification>,
    has_more: bool,
}

impl GraphqlClient {
    pub async fn publish_notification(
        &self,
        message: &str,
        severity: NotificationSeverity,
    ) -> ServiceResult<Notification> {
        in_memory!(self, publish_notification(message, severity));
        validate_notification_message(message)?;

        let project_id = self.active_project_id()?;

        Ok(self
            .execute_with_fragments(
                notifications::PUBLISH_NOTIFICATION,
                &[notifications::NOTIFICATION_FIELDS],
                json!({
                    "project_id": project_id,
                    "message": message,
                    "severity": severity.as_str(),
                }),
                "publishNotification",
            )
            .await?)
    }

    pub async fn list_notifications(
        &self,
        query: NotificationPageQuery,
    ) -> ServiceResult<NotificationPage> {
        in_memory!(self, list_notifications(query));

        if let Some(limit) = query.limit
            && !(1..=NOTIFICATION_BATCH_MAX).contains(&limit)
        {
            return Err(ServiceError::InvalidInput(format!(
                "notification page limit must be between 1 and {NOTIFICATION_BATCH_MAX}, got {limit}"
            )));
        }

        let mut vars = Vars::new()
            .set("project_id", self.active_project_id()?)
            .set("unread_only", query.unread_only)
            .opt("limit", query.limit);

        if let Some(cursor) = query.after {
            vars = vars
                .set(
                    "after_inserted_at",
                    cursor
                        .inserted_at
                        .to_rfc3339_opts(SecondsFormat::Micros, true),
                )
                .set("after_id", cursor.id);
        }

        let page: NotificationPageResponse = self
            .execute_with_fragments(
                notifications::LIST_NOTIFICATIONS,
                &[notifications::NOTIFICATION_FIELDS],
                vars.into_value(),
                "projectNotifications",
            )
            .await?;

        Ok(NotificationPage {
            notifications: page.notifications,
            has_more: page.has_more,
        })
    }

    pub async fn mark_notifications_read(
        &self,
        ids: &[NotificationId],
    ) -> ServiceResult<Vec<Notification>> {
        in_memory!(self, mark_notifications_read(ids));

        if ids.is_empty() || ids.len() > NOTIFICATION_BATCH_MAX {
            return Err(ServiceError::InvalidInput(format!(
                "mark read takes between 1 and {NOTIFICATION_BATCH_MAX} notification IDs, got {}",
                ids.len()
            )));
        }

        Ok(self
            .execute_with_fragments(
                notifications::MARK_NOTIFICATIONS_READ,
                &[notifications::NOTIFICATION_FIELDS],
                json!({ "ids": ids }),
                "markNotificationsRead",
            )
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_harness::MockGql;
    use serde_json::Value;
    use vertebrae_core::notification_service::NotificationCursor;
    use vertebrae_core::{Id, fixture_id as fid};

    fn notification_json(read_at: Value) -> Value {
        json!({
            "id": fid("notif-1"),
            "project_id": fid("test-project"),
            "message": "Build failed",
            "severity": "error",
            "read_at": read_at,
            "inserted_at": "2026-12-13T10:00:01.000007Z",
            "updated_at": "2026-12-13T10:00:01.000007Z",
        })
    }

    #[tokio::test]
    async fn validation_rejects_bad_inputs_before_http() {
        let gql = MockGql::start().await;

        assert!(
            gql.client()
                .publish_notification("   ", NotificationSeverity::Info)
                .await
                .is_err()
        );
        assert!(
            gql.client()
                .list_notifications(NotificationPageQuery {
                    limit: Some(0),
                    ..Default::default()
                })
                .await
                .is_err()
        );
        assert!(
            gql.client()
                .list_notifications(NotificationPageQuery {
                    limit: Some(NOTIFICATION_BATCH_MAX + 1),
                    ..Default::default()
                })
                .await
                .is_err()
        );
        assert!(gql.client().mark_notifications_read(&[]).await.is_err());

        let too_many = vec![Id::fixture("n"); NOTIFICATION_BATCH_MAX + 1];
        assert!(
            gql.client()
                .mark_notifications_read(&too_many)
                .await
                .is_err()
        );
        assert!(gql.requests().await.is_empty());
    }

    #[tokio::test]
    async fn publish_list_paging_and_mark_read_contracts() {
        let gql = MockGql::start().await;

        gql.mock_ok(
            "PublishNotification",
            "publishNotification",
            notification_json(Value::Null),
        )
        .await;
        let published = gql
            .client()
            .publish_notification("Build failed", NotificationSeverity::Error)
            .await
            .unwrap();
        assert_eq!(published.severity, NotificationSeverity::Error);

        gql.mock_ok(
            "ProjectNotifications",
            "projectNotifications",
            json!({ "notifications": [notification_json(Value::Null)], "has_more": true }),
        )
        .await;
        let first = gql
            .client()
            .list_notifications(NotificationPageQuery::default())
            .await
            .unwrap();
        assert!(first.has_more);

        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:01.000007Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        gql.client()
            .list_notifications(NotificationPageQuery {
                unread_only: true,
                after: Some(NotificationCursor {
                    inserted_at: ts,
                    id: Id::fixture("notif-1"),
                }),
                limit: Some(25),
            })
            .await
            .unwrap();

        gql.mock_ok(
            "MarkNotificationsRead",
            "markNotificationsRead",
            json!([notification_json(json!("2026-12-13T10:05:00Z"))]),
        )
        .await;
        let read = gql
            .client()
            .mark_notifications_read(&[Id::fixture("notif-1")])
            .await
            .unwrap();
        assert!(read[0].read_at.is_some());

        let reqs = gql.requests().await;
        assert!(reqs[1]["variables"].get("after_inserted_at").is_none());
        assert!(reqs[1]["variables"].get("limit").is_none());
        assert_eq!(
            reqs[2]["variables"]["after_inserted_at"],
            json!("2026-12-13T10:00:01.000007Z")
        );
        assert_eq!(reqs[2]["variables"]["limit"], json!(25));
    }
}
