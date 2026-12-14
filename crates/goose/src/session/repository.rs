use super::durable::WorkspaceEventHub;
use super::model::LOCAL_WORKSPACE_ID;
use crate::action_required_manager::ActionRequiredManager;
use anyhow::Result;
use sqlx::{PgPool, Row};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const SESSIONS_FOLDER: &str = "sessions";

pub struct SessionStorage {
    pub(super) pool: tokio::sync::OnceCell<PgPool>,
    session_dir: PathBuf,
    managed: bool,
    pub(super) workspace_id: praxis_protocol::WorkspaceId,
    pub(super) action_required: Arc<ActionRequiredManager>,
    pub(super) event_hub: Arc<WorkspaceEventHub>,
    pub(super) quiescing: AtomicBool,
}

impl SessionStorage {
    pub fn workspace_id(&self) -> &praxis_protocol::WorkspaceId {
        &self.workspace_id
    }

    pub fn new(data_dir: PathBuf) -> Self {
        Self::new_for_workspace(
            data_dir,
            praxis_protocol::WorkspaceId(LOCAL_WORKSPACE_ID.to_string()),
        )
    }

    pub fn new_for_workspace(
        data_dir: PathBuf,
        workspace_id: praxis_protocol::WorkspaceId,
    ) -> Self {
        let session_dir = data_dir.join(SESSIONS_FOLDER);
        Self {
            pool: tokio::sync::OnceCell::new(),
            session_dir,
            managed: managed_runtime(),
            workspace_id,
            action_required: Arc::new(ActionRequiredManager::new()),
            event_hub: Arc::new(WorkspaceEventHub::default()),
            quiescing: AtomicBool::new(false),
        }
    }

    #[doc(hidden)]
    pub async fn pool(&self) -> Result<&PgPool> {
        self.pool
            .get_or_try_init(|| async {
                let pool =
                    crate::database::open(&self.session_dir, "sessions", self.managed).await?;
                super::schema::create(&pool).await?;
                Ok(pool)
            })
            .await
    }

    pub(crate) async fn external_agent_session_binding(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, String)>> {
        let row = sqlx::query(
            "SELECT provider_name, provider_session_id FROM external_agent_sessions WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_optional(self.pool().await?)
        .await?;
        row.map(|row| {
            Ok((
                row.try_get("provider_name")?,
                row.try_get("provider_session_id")?,
            ))
        })
        .transpose()
    }

    pub(crate) async fn bind_external_agent_session(
        &self,
        session_id: &str,
        provider_name: &str,
        provider_session_id: &str,
        replace: bool,
    ) -> Result<()> {
        anyhow::ensure!(
            !session_id.trim().is_empty()
                && !provider_name.trim().is_empty()
                && !provider_session_id.trim().is_empty(),
            "external Agent Session binding is incomplete"
        );
        let pool = self.pool().await?;
        let mut tx = crate::database::begin_storage_write(pool).await?;
        if replace {
            sqlx::query(
                r#"
                INSERT INTO external_agent_sessions (
                    session_id, provider_name, provider_session_id
                ) VALUES ($1, $2, $3)
                ON CONFLICT(session_id) DO UPDATE SET
                    provider_name = excluded.provider_name,
                    provider_session_id = excluded.provider_session_id,
                    updated_at = CURRENT_TIMESTAMP
                "#,
            )
            .bind(session_id)
            .bind(provider_name)
            .bind(provider_session_id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                r#"
                INSERT INTO external_agent_sessions (
                    session_id, provider_name, provider_session_id
                ) VALUES ($1, $2, $3)
                ON CONFLICT(session_id) DO NOTHING
                "#,
            )
            .bind(session_id)
            .bind(provider_name)
            .bind(provider_session_id)
            .execute(&mut *tx)
            .await?;
        }
        let binding = sqlx::query(
            "SELECT provider_name, provider_session_id FROM external_agent_sessions WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await?;
        let bound_provider: String = binding.try_get("provider_name")?;
        let bound_session: String = binding.try_get("provider_session_id")?;
        anyhow::ensure!(
            bound_provider == provider_name && bound_session == provider_session_id,
            "Workspace Session is already bound to another external Agent Session"
        );
        tx.commit().await?;
        Ok(())
    }
}

fn managed_runtime() -> bool {
    #[cfg(feature = "acp-http")]
    return crate::runtime::managed_database_active();
    #[cfg(not(feature = "acp-http"))]
    false
}
