use anyhow::Result;
use praxis_protocol::{
    RuntimeId, RuntimeOwnerKey, RuntimeWorkspace, RuntimeWorkspaceCommand,
    RuntimeWorkspaceCommandResult, RuntimeWorkspacePolicy, SafeCheckpoint, UnixMillis,
};
use sha2::{Digest, Sha256};
use sqlx::{Pool, Postgres, Row};
use std::fs;
use std::path::{Path, PathBuf};

const RUNTIME_METADATA_DIRECTORY: &str = ".praxis-runtime";

#[derive(Debug, Clone)]
pub(crate) struct StoredRuntimeWorkspace {
    pub workspace: RuntimeWorkspace,
    pub policy: RuntimeWorkspacePolicy,
    pub checkpoint: Option<SafeCheckpoint>,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredWorkspaceCommand {
    pub command: RuntimeWorkspaceCommand,
    pub result: Option<RuntimeWorkspaceCommandResult>,
}

pub(crate) struct RuntimeMetadataStore {
    pool: Pool<Postgres>,
    private_root: PathBuf,
}

impl RuntimeMetadataStore {
    pub(crate) async fn open(
        workspaces_root: &Path,
        runtime_id: &RuntimeId,
        runtime_owner_key: &RuntimeOwnerKey,
    ) -> Result<Self> {
        let private_root = workspaces_root.join(RUNTIME_METADATA_DIRECTORY);
        prepare_private_directory(&private_root)?;
        let pool = crate::database::open(
            &private_root,
            "runtime-metadata",
            crate::runtime::managed_database_active(),
        )
        .await?;
        let store = Self { pool, private_root };
        store.initialize(runtime_id, runtime_owner_key).await?;
        Ok(store)
    }

    async fn initialize(
        &self,
        runtime_id: &RuntimeId,
        runtime_owner_key: &RuntimeOwnerKey,
    ) -> Result<()> {
        let mut transaction = crate::database::begin_storage_write(&self.pool).await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS runtime_binding (\
                singleton BIGINT PRIMARY KEY CHECK (singleton = 1), \
                binding_sha256 TEXT NOT NULL\
            )",
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS runtime_workspaces (\
                workspace_id TEXT PRIMARY KEY, \
                workspace_json TEXT NOT NULL, \
                policy_json TEXT NOT NULL, \
                checkpoint_json TEXT\
            )",
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS runtime_workspace_commands (\
                command_id TEXT PRIMARY KEY, \
                command_json TEXT NOT NULL, \
                result_json TEXT\
            )",
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS runtime_activity (\
                singleton BIGINT PRIMARY KEY CHECK (singleton = 1), \
                occurred_at BIGINT NOT NULL\
            )",
        )
        .execute(&mut *transaction)
        .await?;
        let expected_binding = runtime_binding(runtime_id, runtime_owner_key);
        sqlx::query(
            "INSERT INTO runtime_binding (singleton, binding_sha256) VALUES (1, $1) ON CONFLICT (singleton) DO NOTHING",
        )
        .bind(&expected_binding)
        .execute(&mut *transaction)
        .await?;
        let actual_binding: String =
            sqlx::query_scalar("SELECT binding_sha256 FROM runtime_binding WHERE singleton = 1")
                .fetch_one(&mut *transaction)
                .await?;
        anyhow::ensure!(
            actual_binding == expected_binding,
            "Praxis Runtime volume belongs to a different Runtime owner"
        );
        sqlx::query(
            "INSERT INTO runtime_activity (singleton, occurred_at) VALUES (1, $1) \
             ON CONFLICT(singleton) DO UPDATE SET occurred_at = GREATEST(runtime_activity.occurred_at, excluded.occurred_at)",
        )
        .bind(now_unix_millis().0)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub(crate) async fn record_activity(&self) -> Result<()> {
        self.store_activity(now_unix_millis()).await
    }

    async fn store_activity(&self, occurred_at: UnixMillis) -> Result<()> {
        anyhow::ensure!(occurred_at.0 > 0, "Runtime activity timestamp is invalid");
        sqlx::query(
            "UPDATE runtime_activity SET occurred_at = GREATEST(occurred_at, $1) WHERE singleton = 1",
        )
        .bind(occurred_at.0)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub(crate) async fn last_activity_at(&self) -> Result<UnixMillis> {
        let occurred_at: i64 =
            sqlx::query_scalar("SELECT occurred_at FROM runtime_activity WHERE singleton = 1")
                .fetch_one(&self.pool)
                .await?;
        anyhow::ensure!(occurred_at > 0, "Runtime activity timestamp is invalid");
        Ok(UnixMillis(occurred_at))
    }

    pub(crate) async fn load_workspaces(&self) -> Result<Vec<StoredRuntimeWorkspace>> {
        let rows = sqlx::query(
            "SELECT workspace_json, policy_json, checkpoint_json \
             FROM runtime_workspaces ORDER BY workspace_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredRuntimeWorkspace {
                    workspace: serde_json::from_str(row.try_get("workspace_json")?)?,
                    policy: serde_json::from_str(row.try_get("policy_json")?)?,
                    checkpoint: row
                        .try_get::<Option<String>, _>("checkpoint_json")?
                        .map(|value| serde_json::from_str(&value))
                        .transpose()?,
                })
            })
            .collect()
    }

    pub(crate) async fn load_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<Option<StoredRuntimeWorkspace>> {
        let row = sqlx::query(
            "SELECT workspace_json, policy_json, checkpoint_json \
             FROM runtime_workspaces WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(StoredRuntimeWorkspace {
                workspace: serde_json::from_str(row.try_get("workspace_json")?)?,
                policy: serde_json::from_str(row.try_get("policy_json")?)?,
                checkpoint: row
                    .try_get::<Option<String>, _>("checkpoint_json")?
                    .map(|value| serde_json::from_str(&value))
                    .transpose()?,
            })
        })
        .transpose()
    }

    pub(crate) async fn begin_command(
        &self,
        command_id: &str,
        command: &RuntimeWorkspaceCommand,
    ) -> Result<StoredWorkspaceCommand> {
        let command_json = serde_json::to_string(command)?;
        sqlx::query(
            "INSERT INTO runtime_workspace_commands \
             (command_id, command_json, result_json) VALUES ($1, $2, NULL) ON CONFLICT (command_id) DO NOTHING",
        )
        .bind(command_id)
        .bind(&command_json)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query(
            "SELECT command_json, result_json FROM runtime_workspace_commands WHERE command_id = $1",
        )
        .bind(command_id)
        .fetch_one(&self.pool)
        .await?;
        let stored_command_json: String = row.try_get("command_json")?;
        anyhow::ensure!(
            stored_command_json == command_json,
            "Runtime Workspace command ID was reused with a different payload"
        );
        Ok(StoredWorkspaceCommand {
            command: serde_json::from_str(&stored_command_json)?,
            result: row
                .try_get::<Option<String>, _>("result_json")?
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
        })
    }

    pub(crate) async fn pending_commands(&self) -> Result<Vec<StoredWorkspaceCommand>> {
        let rows = sqlx::query(
            "SELECT command_json, result_json FROM runtime_workspace_commands \
             WHERE result_json IS NULL ORDER BY command_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredWorkspaceCommand {
                    command: serde_json::from_str(row.try_get("command_json")?)?,
                    result: row
                        .try_get::<Option<String>, _>("result_json")?
                        .map(|value| serde_json::from_str(&value))
                        .transpose()?,
                })
            })
            .collect()
    }

    pub(crate) async fn save_workspace(&self, stored: &StoredRuntimeWorkspace) -> Result<()> {
        self.upsert_workspace(&self.pool, stored).await?;
        Ok(())
    }

    pub(crate) async fn save_workspace_and_complete(
        &self,
        stored: &StoredRuntimeWorkspace,
        result: &RuntimeWorkspaceCommandResult,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        self.upsert_workspace(&mut *transaction, stored).await?;
        complete_command(&mut transaction, result).await?;
        transaction.commit().await?;
        Ok(())
    }

    pub(crate) async fn delete_workspace_and_complete(
        &self,
        workspace_id: &str,
        delete_data: bool,
        result: &RuntimeWorkspaceCommandResult,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM runtime_workspaces WHERE workspace_id = $1")
            .bind(workspace_id)
            .execute(&mut *transaction)
            .await?;
        if delete_data {
            let directory = self
                .private_root
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Runtime Workspace root is unavailable"))?
                .join(workspace_id)
                .join(".praxis/state/sessions");
            let schema = crate::database::storage_schema(&directory, "sessions");
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE"
            )))
            .execute(&mut *transaction)
            .await?;
        }
        complete_command(&mut transaction, result).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn upsert_workspace<'e, E>(
        &self,
        executor: E,
        stored: &StoredRuntimeWorkspace,
    ) -> Result<sqlx::postgres::PgQueryResult>
    where
        E: sqlx::Executor<'e, Database = Postgres>,
    {
        Ok(sqlx::query(
            "INSERT INTO runtime_workspaces \
             (workspace_id, workspace_json, policy_json, checkpoint_json) VALUES ($1, $2, $3, $4) \
             ON CONFLICT(workspace_id) DO UPDATE SET \
                workspace_json = excluded.workspace_json, \
                policy_json = excluded.policy_json, \
                checkpoint_json = excluded.checkpoint_json",
        )
        .bind(&stored.workspace.workspace_id.0)
        .bind(serde_json::to_string(&stored.workspace)?)
        .bind(serde_json::to_string(&stored.policy)?)
        .bind(
            stored
                .checkpoint
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .execute(executor)
        .await?)
    }

    pub(crate) fn deletion_tombstone(&self, workspace_id: &str, command_id: &str) -> PathBuf {
        let digest = Sha256::digest(command_id.as_bytes());
        let suffix = digest[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.private_root
            .join("trash")
            .join(format!("{workspace_id}-{suffix}"))
    }

    pub(crate) fn private_root(&self) -> &Path {
        &self.private_root
    }
}

async fn complete_command(
    transaction: &mut sqlx::Transaction<'_, Postgres>,
    result: &RuntimeWorkspaceCommandResult,
) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE runtime_workspace_commands SET result_json = $1 \
         WHERE command_id = $2 AND result_json IS NULL",
    )
    .bind(serde_json::to_string(result)?)
    .bind(&result.command_id.0)
    .execute(&mut **transaction)
    .await?;
    anyhow::ensure!(
        updated.rows_affected() == 1,
        "Runtime Workspace command was not pending"
    );
    Ok(())
}

fn runtime_binding(runtime_id: &RuntimeId, runtime_owner_key: &RuntimeOwnerKey) -> String {
    let mut digest = Sha256::new();
    digest.update(b"praxis-runtime-volume-binding-v1\0");
    digest.update(runtime_id.0.as_bytes());
    digest.update([0]);
    digest.update(runtime_owner_key.0.as_bytes());
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn prepare_private_directory(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => anyhow::ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Praxis Runtime metadata directory is not a private directory"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;

                fs::DirBuilder::new().mode(0o700).create(path)?;
            }
            #[cfg(not(unix))]
            fs::create_dir(path)?;
        }
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    anyhow::ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Praxis Runtime metadata directory is not a private directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        anyhow::ensure!(
            metadata.uid() == unsafe { libc::geteuid() }
                && metadata.permissions().mode() & 0o077 == 0,
            "Praxis Runtime metadata directory ownership or permissions are invalid"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        anyhow::ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Praxis Runtime metadata directory reparse points are forbidden"
        );
    }
    Ok(())
}

fn now_unix_millis() -> UnixMillis {
    UnixMillis(chrono::Utc::now().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::{prepare_private_directory, RuntimeMetadataStore};
    use praxis_protocol::{RuntimeId, RuntimeOwnerKey, UnixMillis};

    #[tokio::test]
    async fn runtime_activity_is_monotonic_and_persistent() {
        let root = tempfile::tempdir().unwrap();
        let runtime_id = RuntimeId("runtime-activity".to_string());
        let owner_key = RuntimeOwnerKey("owner-activity".to_string());
        let store = RuntimeMetadataStore::open(root.path(), &runtime_id, &owner_key)
            .await
            .unwrap();
        let initial = store.last_activity_at().await.unwrap();
        store
            .store_activity(UnixMillis(initial.0.saturating_sub(1)))
            .await
            .unwrap();
        assert_eq!(store.last_activity_at().await.unwrap(), initial);

        let later = UnixMillis(initial.0 + 3_600_000);
        store.store_activity(later).await.unwrap();
        drop(store);

        let reopened = RuntimeMetadataStore::open(root.path(), &runtime_id, &owner_key)
            .await
            .unwrap();
        assert_eq!(reopened.last_activity_at().await.unwrap(), later);
    }

    #[cfg(unix)]
    #[test]
    fn runtime_metadata_directory_rejects_aliases_and_broad_permissions() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join(".praxis-runtime");
        prepare_private_directory(&directory).unwrap();
        let alias = root.path().join("alias");
        symlink(&directory, &alias).unwrap();
        assert!(prepare_private_directory(&alias).is_err());
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_private_directory(&directory).is_err());
    }
}
