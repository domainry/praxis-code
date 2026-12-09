use super::durable::WorkspaceEventHub;
use super::model::LOCAL_WORKSPACE_ID;
use crate::action_required_manager::ActionRequiredManager;
use anyhow::{ensure, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Pool, Row, Sqlite};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const SESSIONS_FOLDER: &str = "sessions";
pub const DB_NAME: &str = "praxis-code.db";

pub struct SessionStorage {
    pub(super) pool: tokio::sync::OnceCell<Pool<Sqlite>>,
    pub(super) session_dir: PathBuf,
    pub(super) workspace_id: praxis_protocol::WorkspaceId,
    pub(super) action_required: Arc<ActionRequiredManager>,
    pub(super) event_hub: Arc<WorkspaceEventHub>,
    pub(super) quiescing: AtomicBool,
}

impl SessionStorage {
    pub fn workspace_id(&self) -> &praxis_protocol::WorkspaceId {
        &self.workspace_id
    }

    fn create_pool(path: &Path, pool_options: SqlitePoolOptions) -> Result<Pool<Sqlite>> {
        secure_sqlite_file(path)?;

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(30))
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);

        Ok(pool_options.connect_lazy_with(options))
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
                    Self::create_pool(&db_path, SqlitePoolOptions::new().max_connections(1))?;
                super::schema::create(&bootstrap).await?;
                bootstrap.close().await;
                Self::create_pool(&db_path, SqlitePoolOptions::new())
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

fn secure_sqlite_file(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("session database path has no parent directory"))?;

    match fs::symlink_metadata(parent) {
        Ok(metadata) => {
            ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "session database directory is not a private directory"
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.recursive(true).mode(0o700).create(parent)?;
            }
            #[cfg(not(unix))]
            fs::create_dir_all(parent)?;
        }
        Err(error) => return Err(error.into()),
    }

    let directory_metadata = fs::symlink_metadata(parent)?;
    ensure!(
        directory_metadata.is_dir() && !directory_metadata.file_type().is_symlink(),
        "session database directory is not a private directory"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        ensure!(
            directory_metadata.permissions().mode() & 0o077 == 0,
            "session database directory permissions are too broad"
        );

        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "session database is not a regular file");
        ensure!(
            metadata.nlink() == 1,
            "session database has multiple hard links"
        );
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "session database permissions are too broad"
        );
    }

    #[cfg(not(unix))]
    {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(path)?;
        ensure!(
            file.metadata()?.is_file(),
            "session database is not a regular file"
        );
    }

    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::secure_sqlite_file;
    use anyhow::Result;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn secure_sqlite_file_rejects_aliases_and_broad_permissions() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        let database = root.path().join("sessions").join("praxis-code.db");

        secure_sqlite_file(&database)?;
        let metadata = fs::metadata(&database)?;
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

        let alias = root.path().join("database-alias");
        fs::hard_link(&database, &alias)?;
        assert!(secure_sqlite_file(&database).is_err());
        fs::remove_file(alias)?;

        fs::set_permissions(&database, fs::Permissions::from_mode(0o640))?;
        assert!(secure_sqlite_file(&database).is_err());

        Ok(())
    }
}
