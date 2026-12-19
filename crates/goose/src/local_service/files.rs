//! Desktop editor operations within the currently granted local workspace.
mod git;
mod git_commit;
mod items;
#[cfg(test)]
mod project_rules;
pub(super) use git_commit::message_prompt;
pub(crate) mod search;
use super::{check_bearer, now_unix_secs, LocalServiceState};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use cap_std::{
    ambient_authority,
    fs::{Dir, Metadata, OpenOptions},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    project_dir: PathBuf,
    action: String,
    path: PathBuf,
    target: Option<PathBuf>,
    content: Option<String>,
    paths: Option<Vec<PathBuf>>,
    search: Option<search::Params>,
    restore: Option<Vec<RestoreFile>>,
}

pub(super) async fn handle(
    State(state): State<LocalServiceState>,
    headers: HeaderMap,
    Json(mut req): Json<Request>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let denied = || {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"工作区未授权或授权已过期"})),
        )
    };
    let (root, permit) = {
        let mut guard = state.inner.lock().await;
        check_bearer(&headers, &guard.bearer_token)?;
        let grant = guard.grant.as_ref().ok_or_else(denied)?;
        grant
            .validate_active(now_unix_secs())
            .map_err(|_| denied())?;
        let scope = json!([grant.tenant_id, grant.user_id]).to_string();
        let dir = guard.data_dir.join(format!(
            "workspace-{}",
            blake3::hash(scope.as_bytes()).to_hex()
        ));
        let root = guard
            .projects
            .verify_authorized_root(&req.project_dir)
            .map_err(|_| denied())?;
        if !guard.picked.contains(&root)
            && (dir.symlink_metadata().map_err(|_| denied())?.is_symlink()
                || dir.canonicalize().map_err(|_| denied())? != root)
        {
            return Err(denied());
        }
        req.project_dir = root.clone();
        let permit = match req.action.as_str() {
            "restoreFiles"
            | "writeFile"
            | "createFile"
            | "createDirectory"
            | "copyItem"
            | "renameItem"
            | "deleteItem"
            | "git:stageFiles"
            | "git:unstageFiles"
            | "git:discardChanges"
            | "git:ensureGitRepo"
            | "git:commitChanges"
            | "git:undoLastCommit"
            | "git:stash"
            | "git:stashStaged"
            | "git:stashIncludeUntracked"
            | "git:stashApply"
            | "git:stashPop"
            | "git:stashDrop"
            | "git:stashDropAll"
            | "git:setGitConfig" => {
                let lock = guard.project_locks.entry(root.clone()).or_default().clone();
                Some(lock.try_lock_owned().map_err(|_| {
                    (
                        StatusCode::CONFLICT,
                        Json(json!({"error":"工作区正在执行任务，请稍后再试"})),
                    )
                })?)
            }
            _ => None,
        };
        (
            Dir::open_ambient_dir(root, ambient_authority()).map_err(|_| denied())?,
            permit,
        )
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        execute(&root, &req)
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"文件服务异常"})),
        )
    })?
    .map(Json)
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":e.to_string()})),
        )
    })
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "禁止访问工作区外路径、链接或受保护的文件",
    )
}
fn safe(path: &Path) -> io::Result<&Path> {
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".verdent-trash") {
            return Err(denied());
        }
    }
    Ok(path)
}
fn stat(root: &Dir, path: &Path) -> io::Result<Option<Metadata>> {
    let path = safe(path)?;
    if path.as_os_str().is_empty() {
        return root.dir_metadata().map(Some);
    }
    let mut current = PathBuf::new();
    let mut result = None;
    for part in path.components() {
        current.push(part);
        match root.symlink_metadata(&current) {
            Ok(m) if m.is_file() || m.is_dir() => result = Some(m),
            Ok(_) => return Err(denied()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(result)
}
fn kind(m: &Metadata) -> &'static str {
    if m.is_dir() {
        "directory"
    } else {
        "file"
    }
}
fn info(path: &Path, m: &Metadata) -> Value {
    let mtime = m
        .modified()
        .ok()
        .and_then(|v| v.into_std().duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_millis() as u64);
    json!({"name":path.file_name().unwrap_or_default().to_string_lossy(),"size":m.len(),"mtime":mtime,"isDirectory":m.is_dir(),"type":kind(m)})
}
fn execute(root: &Dir, r: &Request) -> io::Result<Value> {
    let path = &r.path;
    let meta = stat(root, path)?;
    let existing = || {
        meta.as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "文件不存在"))
    };
    match r.action.as_str() {
        action if action.starts_with("git:") && existing()?.is_dir() => {
            git::run(root, r).map_err(io::Error::other)
        }
        "searchFiles" | "grepSearch" if existing()?.is_dir() => search::run(root, r),
        "restoreFiles" => {
            restore_files(root, r.restore.as_deref().ok_or_else(denied)?)?;
            Ok(Value::Null)
        }
        "checkPathType" => Ok(json!(meta.as_ref().map(kind))),
        "batchCheckPathType" => {
            let mut results = vec![];
            for p in r.paths.iter().flatten() {
                results.push(json!({"path":p,"type":stat(root,p)?.as_ref().map(kind)}))
            }
            Ok(json!(results))
        }
        "getFileStat" => Ok(meta.as_ref().map_or(Value::Null, |m| info(path, m))),
        "listDirectory" => {
            if !existing()?.is_dir() {
                return Err(denied());
            }
            let mut entries = vec![];
            for entry in if path.as_os_str().is_empty() {
                root.entries()?
            } else {
                root.read_dir(path)?
            } {
                let entry = entry?;
                let p = path.join(entry.file_name());
                if safe(&p).is_err() {
                    continue;
                }
                if let Ok(m) = root.symlink_metadata(&p) {
                    if m.is_file() || m.is_dir() {
                        entries.push(info(&p, &m))
                    }
                }
            }
            Ok(Value::Array(entries))
        }
        _ if path.as_os_str().is_empty() => Err(denied()),
        "readFile" | "readFileBuffer" => {
            if !existing()?.is_file() {
                return Err(denied());
            }
            let file = root.open(path)?;
            #[cfg(unix)]
            {
                use cap_std::fs::MetadataExt;
                if file.metadata()?.nlink() != 1 {
                    return Err(denied());
                }
            }
            let mut data = vec![];
            const MAX: u64 = 16 * 1024 * 1024;
            file.take(MAX + 1).read_to_end(&mut data)?;
            if data.len() as u64 > MAX {
                return Err(io::Error::other("文件超过 16 MiB"));
            }
            if r.action == "readFileBuffer" {
                return Ok(json!(STANDARD.encode(data)));
            }
            Ok(json!(
                String::from_utf8(data).map_err(|_| io::Error::other("文件不是 UTF-8 文本"))?
            ))
        }
        "createFile" | "writeFile" => {
            let content = r.content.as_ref().ok_or_else(denied)?;
            if r.action == "createFile" || meta.is_none() {
                let mut file =
                    root.open_with(path, OpenOptions::new().write(true).create_new(true))?;
                file.write_all(content.as_bytes())?;
            } else {
                let m = existing()?;
                if !m.is_file() || m.permissions().readonly() {
                    return Err(denied());
                }
                let tmp = path.with_file_name(format!(".verdent-{}", uuid::Uuid::new_v4()));
                let mut file =
                    root.open_with(&tmp, OpenOptions::new().write(true).create_new(true))?;
                let saved = (|| {
                    file.set_permissions(m.permissions())?;
                    file.write_all(content.as_bytes())?;
                    file.sync_all()?;
                    root.rename(&tmp, root, path)
                })();
                if saved.is_err() {
                    let _ = root.remove_file(&tmp);
                }
                saved?;
            }
            Ok(Value::Null)
        }
        "createDirectory" => {
            root.create_dir(path)?;
            Ok(Value::Null)
        }
        "deleteItem" => {
            existing()?;
            items::trash_item(root, r, items::recycle)?;
            Ok(Value::Null)
        }
        "renameItem" | "copyItem" => {
            existing()?;
            items::transfer(root, r)?;
            Ok(Value::Null)
        }
        _ => Err(io::Error::other("不支持的工作区操作")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_stays_inside_granted_root() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let op = |action: &str, path: &str| {
            execute(
                &dir,
                &Request {
                    action: action.into(),
                    path: path.into(),
                    project_dir: temp.path().into(),
                    target: None,
                    paths: None,
                    search: None,
                    restore: None,
                    content: Some("hello".into()),
                },
            )
        };
        op("createFile", "demo").unwrap();
        assert!(op("createFile", "demo").is_err());
        op("writeFile", "demo").unwrap();
        assert_eq!(op("readFile", "demo").unwrap(), "hello");
        assert_eq!(
            op("listDirectory", "").unwrap().as_array().unwrap().len(),
            1
        );
        for p in [
            "../outside",
            "/etc/passwd",
            ".git/config",
            "nested/../../outside",
        ] {
            assert!(op("readFile", p).is_err());
            assert!(op("writeFile", p).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path().parent().unwrap(), temp.path().join("escape"))
                .unwrap();
            assert!(op("writeFile", "escape/probe").is_err());
        }
    }
}

#[derive(Deserialize)]
struct RestoreFile {
    path: PathBuf,
    expected: Option<String>,
    original: Option<String>,
}

fn matches_text(root: &Dir, path: &Path, expected: Option<&str>) -> io::Result<bool> {
    match (stat(root, path)?, expected) {
        (None, None) => Ok(true),
        (Some(m), Some(text)) if m.is_file() && m.len() == text.len() as u64 => {
            let file = root.open(path)?;
            #[cfg(unix)]
            {
                use cap_std::fs::MetadataExt;
                if file.metadata()?.nlink() != 1 {
                    return Err(denied());
                }
            }
            let mut bytes = Vec::new();
            file.take(text.len() as u64 + 1).read_to_end(&mut bytes)?;
            Ok(bytes == text.as_bytes())
        }
        _ => Ok(false),
    }
}

// Compare the entire selection before touching any file. Move each old version
// aside, verify again and install without clobbering concurrent editor saves.
fn restore_files(root: &Dir, files: &[RestoreFile]) -> io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    if files.is_empty() || files.len() > 100 {
        return Err(denied());
    }
    let conflict = |p: &Path| io::Error::other(format!("{} 已发生变化，无法放弃更改", p.display()));
    for f in files {
        if f.path.as_os_str().is_empty() || !seen.insert(&f.path) || f.original == f.expected {
            return Err(denied());
        }
        if !matches_text(root, &f.path, f.expected.as_deref())? {
            return Err(conflict(&f.path));
        }
    }
    let mut applied = Vec::new();
    let result = (|| {
        for f in files {
            let sibling = || {
                f.path
                    .with_file_name(format!(".verdent-{}", uuid::Uuid::new_v4()))
            };
            let old = if f.expected.is_some() {
                let backup = sibling();
                root.rename(&f.path, root, &backup)?;
                Some(backup)
            } else {
                None
            };
            applied.push((f, old, false));
            let (_, backup, installed) = applied.last_mut().unwrap();
            if let Some(path) = backup.as_ref() {
                if !matches_text(root, path, f.expected.as_deref())? {
                    return Err(conflict(&f.path));
                }
            }
            if let Some(text) = &f.original {
                let staged = sibling();
                let mut opts = OpenOptions::new();
                opts.create_new(true).write(true);
                #[cfg(unix)]
                {
                    use cap_std::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let mut file = root.open_with(&staged, &opts)?;
                let saved = (|| {
                    if let Some(path) = backup.as_ref() {
                        file.set_permissions(root.metadata(path)?.permissions())?;
                    }
                    file.write_all(text.as_bytes())?;
                    file.sync_all()?;
                    root.hard_link(&staged, root, &f.path)
                })();
                let _ = root.remove_file(&staged);
                saved?;
                *installed = true;
            }
        }
        Ok(())
    })();
    let mut recovery = Vec::new();
    for (f, backup, installed) in applied.into_iter().rev() {
        if result.is_err()
            && installed
            && matches_text(root, &f.path, f.original.as_deref()).unwrap_or(false)
        {
            let _ = root.remove_file(&f.path);
        }
        if let Some(path) = backup {
            if result.is_err() && root.hard_link(&path, root, &f.path).is_err() {
                recovery.push(format!("{} → {}", path.display(), f.path.display()));
            } else {
                let _ = root.remove_file(path);
            }
        }
    }
    if !recovery.is_empty() {
        return Err(io::Error::other(format!(
            "检测到并发写入，保留了备份：{}",
            recovery.join("，")
        )));
    }
    result
}

#[cfg(test)]
#[test]
fn restore_checks_all_paths_before_reverting_a_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = Dir::open_ambient_dir(tmp.path(), ambient_authority()).unwrap();
    dir.write("edit", "new").unwrap();
    dir.write("add", "external edit").unwrap();
    let files = [
        RestoreFile {
            path: "edit".into(),
            original: Some("old".into()),
            expected: Some("new".into()),
        },
        RestoreFile {
            path: "add".into(),
            original: None,
            expected: Some("added".into()),
        },
        RestoreFile {
            path: "deleted".into(),
            original: Some("".into()),
            expected: None,
        },
    ];
    assert!(restore_files(&dir, &files).is_err());
    assert_eq!(dir.read_to_string("edit").unwrap(), "new");
    assert_eq!(dir.read_to_string("add").unwrap(), "external edit");
    dir.write("add", "added").unwrap();
    restore_files(&dir, &files).unwrap();
    assert_eq!(dir.read_to_string("edit").unwrap(), "old");
    assert!(!dir.exists("add"));
    assert_eq!(dir.read_to_string("deleted").unwrap(), "");
    assert_eq!(dir.entries().unwrap().count(), 2);
    assert!(restore_files(&dir, &files).is_err());
}
