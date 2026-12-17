use super::SessionManager;
use anyhow::{ensure, Result};

#[derive(serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceProject {
    pub id: String,
    pub name: String,
    #[sqlx(json)]
    pub roots: Vec<String>,
    pub pinned: bool,
    pub deleted: bool,
    pub position: i32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ProjectChange {
    Save {
        id: Option<String>,
        name: String,
        roots: Vec<String>,
        pinned: bool,
    },
    Delete {
        id: String,
    },
    Restore {
        id: String,
    },
    Reorder {
        ids: Vec<String>,
    },
    Move {
        session: String,
        id: String,
        #[serde(rename = "addMissingRoot")]
        add_missing_root: bool,
    },
}

impl SessionManager {
    pub(crate) async fn workspace_projects(&self) -> Result<Vec<WorkspaceProject>> {
        Ok(sqlx::query_as("SELECT * FROM workspace_projects WHERE workspace_id=$1 ORDER BY position,created_at,id").bind(&self.storage.workspace_id().0).fetch_all(self.storage.read_pool().await?).await?)
    }
    pub(crate) async fn change_project(
        &self,
        change: ProjectChange,
        base: &std::path::Path,
    ) -> Result<Option<String>> {
        let ws = &self.storage.workspace_id().0;
        let mut tx = crate::database::begin_storage_write(self.storage.pool().await?).await?;
        let now = chrono::Utc::now().timestamp_millis();
        let mut saved = None;
        let deleting = matches!(change, ProjectChange::Delete { .. });
        match change {
            ProjectChange::Save {
                id,
                name,
                roots,
                pinned,
            } => {
                ensure!(!roots.is_empty() && !name.trim().is_empty());
                let id = if let Some(id) = id {
                    ensure!(sqlx::query("UPDATE workspace_projects SET name=$3,roots=$4,pinned=$5,updated_at=$6 WHERE workspace_id=$1 AND id=$2 AND NOT deleted").bind(ws).bind(&id).bind(name).bind(sqlx::types::Json(roots)).bind(pinned).bind(now).execute(&mut *tx).await?.rows_affected()==1);
                    id
                } else {
                    let id = uuid::Uuid::new_v4().to_string();
                    sqlx::query("INSERT INTO workspace_projects(workspace_id,id,name,roots,pinned,position,created_at,updated_at) SELECT $1,$2,$3,$4,$5,COALESCE(MAX(position)+1,0),$6,$6 FROM workspace_projects WHERE workspace_id=$1").bind(ws).bind(&id).bind(name).bind(sqlx::types::Json(roots)).bind(pinned).bind(now).execute(&mut *tx).await?;
                    id
                };
                saved = Some(id);
            }
            ProjectChange::Delete { id } | ProjectChange::Restore { id } => {
                ensure!(sqlx::query("UPDATE workspace_projects SET deleted=$3,updated_at=$4 WHERE workspace_id=$1 AND id=$2").bind(ws).bind(&id).bind(deleting).bind(now).execute(&mut *tx).await?.rows_affected()==1);
                saved = Some(id);
            }
            ProjectChange::Reorder { ids } => {
                ensure!(sqlx::query("UPDATE workspace_projects AS p SET position=r.key,updated_at=$3 FROM json_each($2) AS r WHERE workspace_id=$1 AND p.id=r.value AND NOT deleted").bind(ws).bind(sqlx::types::Json(&ids)).bind(now).execute(&mut *tx).await?.rows_affected()==ids.len() as u64);
            }
            ProjectChange::Move {
                session,
                id,
                add_missing_root,
            } => {
                let cwd:String=sqlx::query_scalar("SELECT working_dir FROM sessions WHERE workspace_id=$1 AND id=$2 AND session_type='user'").bind(ws).bind(&session).fetch_one(&mut *tx).await?;
                let relative = std::path::Path::new(&cwd)
                    .strip_prefix(base)?
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("Invalid path"))?;
                ensure!(!relative.is_empty());
                let sqlx::types::Json(roots):sqlx::types::Json<Vec<String>>=sqlx::query_scalar("SELECT roots FROM workspace_projects WHERE workspace_id=$1 AND id=$2 AND NOT deleted").bind(ws).bind(&id).fetch_one(&mut *tx).await?;
                if !roots.iter().any(|r| r == relative) {
                    ensure!(add_missing_root);
                    sqlx::query("UPDATE workspace_projects SET roots=json_insert(roots,'$[#]',$3),updated_at=$4 WHERE workspace_id=$1 AND id=$2").bind(ws).bind(&id).bind(relative).bind(now).execute(&mut *tx).await?;
                }
                sqlx::query("UPDATE sessions SET project_id=$3 WHERE workspace_id=$1 AND id=$2")
                    .bind(ws)
                    .bind(session)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionType;

    #[tokio::test]
    async fn project_roots_and_order_survive_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = SessionManager::new(dir.path().to_owned());
        let mut ids = Vec::new();
        for name in ["src", "测试"] {
            ids.push(
                manager
                    .change_project(
                        ProjectChange::Save {
                            id: None,
                            name: name.into(),
                            roots: vec![name.into()],
                            pinned: false,
                        },
                        dir.path(),
                    )
                    .await?
                    .unwrap(),
            );
        }
        ids.reverse();
        manager
            .change_project(ProjectChange::Reorder { ids: ids.clone() }, dir.path())
            .await?;
        let session = manager
            .create_session(
                dir.path().join("extra"),
                "test".into(),
                SessionType::User,
                Default::default(),
            )
            .await?;
        manager
            .change_project(
                ProjectChange::Move {
                    session: session.id,
                    id: ids[0].clone(),
                    add_missing_root: true,
                },
                dir.path(),
            )
            .await?;
        drop(manager);
        let manager = SessionManager::new(dir.path().to_owned());
        let projects = manager.workspace_projects().await?;
        assert_eq!(projects[0].roots, ["测试", "extra"]);
        assert_eq!(projects[1].id, ids[1]);
        Ok(())
    }
}
