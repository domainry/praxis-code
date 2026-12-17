use super::repository::SessionStorage;
use super::session_manager::role_to_string;
use crate::conversation::message::{Message, MessageMetadata};
use crate::conversation::Conversation;
use anyhow::Result;
use rmcp::model::Role;
use sqlx::{Pool, Sqlite};
use std::collections::HashMap;

impl SessionStorage {
    pub(super) async fn get_conversation(&self, session_id: &str) -> Result<Conversation> {
        let pool = self.read_pool().await?;
        let rows = sqlx::query_as::<_, (String, String, i64, Option<String>, Option<String>)>(
            // Order by created_timestamp, then by id to break ties. created_timestamp is in seconds,
            // so messages created in the same second (e.g., tool request and response) need to
            // maintain their insertion order via the auto-increment id.
            "SELECT role, content_json, created_timestamp, metadata_json, message_id FROM messages WHERE session_id = $1 ORDER BY created_timestamp, id",
        )
            .bind(session_id)
            .fetch_all(pool)
            .await?;

        let mut messages = Vec::new();
        for (role_str, content_json, created_timestamp, metadata_json, message_id) in
            rows.into_iter()
        {
            let role = match role_str.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => anyhow::bail!("stored message role is invalid"),
            };

            let content = serde_json::from_str(&content_json)?;
            let metadata_json = metadata_json
                .ok_or_else(|| anyhow::anyhow!("stored message metadata is missing"))?;
            let metadata = serde_json::from_str(&metadata_json)?;

            let mut message = Message::new(role, created_timestamp, content);
            message.metadata = metadata;
            if let Some(id) = message_id {
                message = message.with_id(id);
            }
            messages.push(message);
        }

        Ok(Conversation::new_unvalidated(messages))
    }

    pub(super) async fn add_message(&self, session_id: &str, message: &Message) -> Result<()> {
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;

        let metadata_json = serde_json::to_string(&message.metadata)?;
        // Messages are read back ordered by (created_timestamp, id), so one built
        // before the messages it is appended after would sort ahead of them —
        // operations do that whenever they prepare a reply and fill it in while a
        // tool runs. Never move a message ahead of what is already stored.
        let latest: Option<i64> =
            sqlx::query_scalar("SELECT MAX(created_timestamp) FROM messages WHERE session_id = $1")
                .bind(session_id)
                .fetch_one(&mut *tx)
                .await?;
        let created = message.created.max(latest.unwrap_or(message.created));

        let message_id = message
            .id
            .clone()
            .unwrap_or_else(|| format!("msg_{}_{}", session_id, uuid::Uuid::new_v4()));

        sqlx::query(
            r#"
            INSERT INTO messages (message_id, session_id, role, content_json, created_timestamp, metadata_json)
            VALUES ($1, $2, $3, $4, $5, $6)
        "#,
        )
        .bind(message_id)
        .bind(session_id)
        .bind(role_to_string(&message.role))
        .bind(serde_json::to_string(&message.content)?)
        .bind(created)
        .bind(metadata_json)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE sessions SET updated_at = CURRENT_TIMESTAMP WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn replace_conversation_inner(
        pool: &Pool<Sqlite>,
        session_id: &str,
        conversation: &Conversation,
    ) -> Result<()> {
        let mut tx = crate::database::begin_storage_write(pool).await?;

        sqlx::query("DELETE FROM messages WHERE session_id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;

        for message in conversation.messages() {
            let metadata_json = serde_json::to_string(&message.metadata)?;

            let message_id = message
                .id
                .clone()
                .unwrap_or_else(|| format!("msg_{}_{}", session_id, uuid::Uuid::new_v4()));

            sqlx::query(
                r#"
            INSERT INTO messages (message_id, session_id, role, content_json, created_timestamp, metadata_json)
            VALUES ($1, $2, $3, $4, $5, $6)
        "#,
            )
            .bind(message_id)
            .bind(session_id)
            .bind(role_to_string(&message.role))
            .bind(serde_json::to_string(&message.content)?)
            .bind(message.created)
            .bind(metadata_json)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn replace_conversation(
        &self,
        session_id: &str,
        conversation: &Conversation,
    ) -> Result<()> {
        let pool = self.pool().await?;
        Self::replace_conversation_inner(pool, session_id, conversation).await
    }

    pub(super) async fn save_compacted_conversation(
        &self,
        session_id: &str,
        conversation: &Conversation,
    ) -> Result<()> {
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        let mut matched_rows = HashMap::new();
        for message in conversation.messages() {
            let message_id = message
                .id
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("compacted conversation message has no id"))?;
            let stored_metadata_json = sqlx::query_as::<_, (i64, Option<String>)>(
                "SELECT id, metadata_json FROM messages WHERE session_id = $1 AND message_id = $2 AND id > $3 ORDER BY id LIMIT 1",
            )
            .bind(session_id)
            .bind(message_id)
            .bind(matched_rows.get(message_id).copied().unwrap_or(0))
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((row_id, stored_metadata_json)) = stored_metadata_json {
                matched_rows.insert(message_id, row_id);
                let stored_metadata_json = stored_metadata_json
                    .ok_or_else(|| anyhow::anyhow!("stored message metadata is missing"))?;
                let mut metadata: MessageMetadata = serde_json::from_str(&stored_metadata_json)?;
                metadata.agent_visible = message.metadata.agent_visible;
                sqlx::query("UPDATE messages SET metadata_json = $1 WHERE id = $2")
                    .bind(serde_json::to_string(&metadata)?)
                    .bind(row_id)
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query(
                    "INSERT INTO messages (message_id, session_id, role, content_json, created_timestamp, metadata_json) VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(message_id)
                .bind(session_id)
                .bind(role_to_string(&message.role))
                .bind(serde_json::to_string(&message.content)?)
                .bind(message.created)
                .bind(serde_json::to_string(&message.metadata)?)
                .execute(&mut *tx)
                .await?;
            }
        }

        sqlx::query("UPDATE sessions SET updated_at = CURRENT_TIMESTAMP WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
