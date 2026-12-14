use super::repository::SessionStorage;
use anyhow::Result;

impl SessionStorage {
    pub(super) async fn set_session_tags(
        &self,
        session_id: &str,
        tags: &[(String, String)],
    ) -> Result<()> {
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        for (key, value) in tags {
            sqlx::query(
                "INSERT INTO session_tags (session_id, key, value) VALUES ($1, $2, $3) ON CONFLICT(session_id, key) DO UPDATE SET value = excluded.value",
            )
            .bind(session_id)
            .bind(key)
            .bind(value)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
