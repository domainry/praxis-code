//! Folders selected in the native desktop picker. A generic project authorization
//! alone does not grant access to the desktop file editor.
use super::*;
use std::{collections::BTreeSet, fs, path::Path};
type Reply = Result<Json<Value>, (StatusCode, Json<Value>)>;
enum Change {
    List,
    Add(Vec<PathBuf>),
    Forget(PathBuf),
}

pub(super) async fn list(State(state): State<LocalServiceState>, headers: HeaderMap) -> Reply {
    update(state, headers, Change::List).await
}
// Only the native folder picker issues PUT. The renderer bridge only accepts GET and POST.
pub(super) async fn add(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(paths): Json<Vec<PathBuf>>,
) -> Reply {
    update(state, headers, Change::Add(paths)).await
}
pub(super) async fn forget(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(req): Json<AuthorizeProjectRequest>,
) -> Reply {
    update(state, headers, Change::Forget(req.project_dir.into())).await
}

fn check(root: &Path, data: &Path) -> Result<(), String> {
    if !root.is_absolute()
        || root.canonicalize().as_deref().ok() != Some(root)
        || root.starts_with(data)
        || data.starts_with(root)
        || dirs::home_dir().is_some_and(|home| home.starts_with(root))
    {
        return Err(
            "请选择具体项目目录，不能选择系统根目录、用户主目录、Praxis 数据目录或失效链接".into(),
        );
    }
    LocalProjectRegistry::default().authorize(root).map(|_| ())
}

fn sync(inner: &mut LocalServiceInner, change: Change) -> Result<Value, String> {
    let grant = inner.grant.as_ref().ok_or("设备未授权")?;
    grant.validate_active(now_unix_secs())?;
    let scope = json!([grant.tenant_id, grant.user_id]).to_string();
    let data = inner
        .data_dir
        .canonicalize()
        .map_err(|_| "本机数据目录不可用")?;
    let file = data.join(format!(
        "projects-{}.json",
        blake3::hash(scope.as_bytes()).to_hex()
    ));
    let mut roots: BTreeSet<PathBuf> = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {
            serde_json::from_slice(&fs::read(&file).map_err(|_| "无法读取项目列表")?)
                .map_err(|_| "项目列表损坏")?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        _ => return Err("项目列表不可用".into()),
    };
    let mut selected = vec![];
    let save = !matches!(change, Change::List);
    match change {
        Change::List => {}
        Change::Add(paths) => {
            for path in paths {
                check(&path, &data)?;
                roots.insert(path.clone());
                selected.push(path);
            }
        }
        Change::Forget(path) => {
            if inner
                .project_locks
                .get(&path)
                .is_some_and(|lock| lock.try_lock().is_err())
            {
                return Err("请先停止该项目正在运行的任务".into());
            }
            if !roots.remove(&path) {
                return Err("找不到已打开的项目".into());
            }
        }
    }
    if save {
        let tmp = tempfile::NamedTempFile::new_in(&data).map_err(|_| "无法保存项目列表")?;
        serde_json::to_writer(tmp.as_file(), &roots).map_err(|_| "写入项目列表失败")?;
        tmp.persist(&file).map_err(|_| "保存项目列表失败")?;
    }
    // Offline drives stay in the saved list but are never redirected to a different directory.
    roots.retain(|p| check(p, &data).is_ok());
    for old in inner.picked.difference(&roots) {
        inner.projects.revoke(old);
    }
    for p in &roots {
        inner.projects.authorize(p)?;
    }
    inner.picked = roots;
    Ok(json!({"paths":inner.picked,"selected":selected}))
}

async fn update(state: LocalServiceState, headers: HeaderMap, change: Change) -> Reply {
    let mut guard = state.inner.clone().lock_owned().await;
    check_bearer(&headers, &guard.bearer_token)?;
    tokio::task::spawn_blocking(move || sync(&mut guard, change))
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"项目服务异常"})),
            )
        })?
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({"error":e}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn selected_folders_are_account_scoped_and_removal_keeps_files() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let data = base.join("state");
        let project = base.join("project");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&project).unwrap();
        fs::write(project.join("keep"), "original").unwrap();
        let state = LocalServiceState::new(
            LocalServiceConfig {
                port: 0,
                bearer_token: "test".into(),
                data_dir: data.clone(),
                initial_grant: Some(LocalDeviceGrant {
                    tenant_id: "test".into(),
                    user_id: "a".into(),
                    device_id: "local".into(),
                    grant_id: None,
                    control_url: None,
                    control_bearer_token: None,
                    authorized_model_routes: vec![],
                    approved_plugins: vec![],
                    require_tool_approval: true,
                    expires_at_unix: 0,
                    revoked: false,
                }),
            },
            Arc::new(Notify::new()),
        );
        let mut g = state.inner.lock().await;
        assert!(sync(&mut g, Change::Add(vec![base, data])).is_err());
        sync(&mut g, Change::Add(vec![project.clone()])).unwrap();
        assert!(g.projects.verify_authorized_root(&project).is_ok());
        g.grant.as_mut().unwrap().user_id = "b".into();
        assert_eq!(sync(&mut g, Change::List).unwrap()["paths"], json!([]));
        g.grant.as_mut().unwrap().user_id = "a".into();
        assert_eq!(
            sync(&mut g, Change::List).unwrap()["paths"],
            json!([project])
        );
        sync(&mut g, Change::Forget(project.clone())).unwrap();
        assert!(g.projects.verify_authorized_root(&project).is_err());
        assert_eq!(
            fs::read_to_string(project.join("keep")).unwrap(),
            "original"
        );
    }
}
