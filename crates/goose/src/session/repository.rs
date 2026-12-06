use super::durable::WorkspaceEventHub;
use super::model::LOCAL_WORKSPACE_ID;
use crate::action_required_manager::ActionRequiredManager;
use anyhow::Result;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Pool, Row, Sqlite};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const SESSIONS_FOLDER: &str = "sessions";
pub const DB_NAME: &str = "domainry-code.db";
pub const WORKSPACE_ID_ENV: &str = "DOMAINRY_WORKSPACE_ID";

pub struct SessionStorage {
    pub(super) pool: tokio::sync::OnceCell<Pool<Sqlite>>,
    pub(super) session_dir: PathBuf,
    pub(super) workspace_id: domainry_code_protocol::WorkspaceId,
    pub(super) action_required: Arc<ActionRequiredManager>,
    pub(super) event_hub: Arc<WorkspaceEventHub>,
    pub(super) quiescing: AtomicBool,
}

impl SessionStorage {
    pub fn workspace_id(&self) -> &domainry_code_protocol::WorkspaceId {
        &self.workspace_id
    }

    fn create_pool(path: &Path, pool_options: SqlitePoolOptions) -> Pool<Sqlite> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("Failed to create session database directory");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                    .expect("Failed to secure session database directory");
            }
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(30))
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);

        pool_options.connect_lazy_with(options)
    }

    pub fn new(data_dir: PathBuf) -> Self {
        let workspace_id = std::env::var(WORKSPACE_ID_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| LOCAL_WORKSPACE_ID.to_string());
        Self::new_for_workspace(data_dir, domainry_code_protocol::WorkspaceId(workspace_id))
    }

    pub fn new_for_workspace(
        data_dir: PathBuf,
        workspace_id: domainry_code_protocol::WorkspaceId,
    ) -> Self {
        let session_dir = data_dir.join(SESSIONS_FOLDER);
        Self {
            pool: tokio::sync::OnceCell::new(),
            session_dir,
            workspace_id,
            action_required: Arc::new(ActionRequiredManager::new()),
            event_hub: Arc::new(WorkspaceEventHub::default()),
            quiescing: AtomicBool::new(false),
        }
    }

    pub(crate) async fn pool(&self) -> Result<&Pool<Sqlite>> {
        self.pool
            .get_or_try_init(|| async {
                let db_path = self.session_dir.join(DB_NAME);
                let bootstrap =
                    Self::create_pool(&db_path, SqlitePoolOptions::new().max_connections(1));
                super::schema::create(&bootstrap).await?;
                bootstrap.close().await;
                Ok::<_, anyhow::Error>(Self::create_pool(&db_path, SqlitePoolOptions::new()))
            })
            .await
    }

    pub(crate) async fn external_agent_session_binding(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, String)>> {
        let row = sqlx::query(
            "SELECT provider_name, provider_session_id FROM external_agent_sessions WHERE session_id = ?",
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
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        if replace {
            sqlx::query(
                r#"
                INSERT INTO external_agent_sessions (
                    session_id, provider_name, provider_session_id
                ) VALUES (?, ?, ?)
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
                ) VALUES (?, ?, ?)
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
            "SELECT provider_name, provider_session_id FROM external_agent_sessions WHERE session_id = ?",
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
