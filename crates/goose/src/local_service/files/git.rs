//! Git operations for the authorized Deck project. No process execution or parent discovery.
mod discard;
mod refs;
use super::*;
use crate::confined_git::{entry, head_tree, open_confined_repository};
use anyhow::{bail, ensure, Result};
use git2::{BranchType, Repository, RepositoryState, Status, StatusOptions};

fn valid(path: &Path) -> Result<()> {
    safe(path)?;
    ensure!(
        !path.as_os_str().is_empty() && !path.starts_with(".praxis"),
        "受保护的文件"
    );
    Ok(())
}

fn tree(root: &Dir, req: &Request) -> Result<Value> {
    let mut todo = vec![req.path.clone()];
    let mut roots = vec![];
    let mut remaining = 20000;
    while let Some(path) = todo.pop() {
        let dir = req.project_dir.join(&path);
        if open_confined_repository(&dir).is_ok() {
            roots.push(json!({"gitRepoPath":dir,"name":dir.file_name().unwrap_or_default().to_string_lossy(),"parentGitRepoPath":null,"isSubmodule":false,"submodulePath":null,"children":[]}));
            continue;
        }
        if path.components().count() >= 12 {
            continue;
        }
        let entries = if path.as_os_str().is_empty() {
            root.entries()?
        } else {
            root.read_dir(&path)?
        };
        for item in entries.flatten() {
            ensure!(remaining > 0, "仓库扫描超出限制");
            remaining -= 1;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "__pycache__"
                )
            {
                continue;
            }
            if item.file_type()?.is_dir() {
                todo.push(path.join(name));
            }
        }
    }
    roots.sort_by(|a, b| a["gitRepoPath"].as_str().cmp(&b["gitRepoPath"].as_str()));
    let now = chrono::Utc::now().timestamp_millis();
    Ok(json!({"roots":roots,"version":now,"generatedAt":now}))
}

fn status(repo: &Repository, root: &Dir, req: &Request) -> Result<Value> {
    let head = repo.find_reference("HEAD")?;
    let branch = head
        .symbolic_target()
        .and_then(|s| s.strip_prefix("refs/heads/"))
        .unwrap_or("HEAD");
    let upstream = repo
        .find_branch(branch, BranchType::Local)
        .and_then(|b| b.upstream())
        .ok();
    let (ahead, behind) = match (
        repo.head().ok().and_then(|h| h.target()),
        upstream.as_ref().and_then(|b| b.get().target()),
    ) {
        (Some(a), Some(b)) => repo.graph_ahead_behind(a, b)?,
        _ => (0, 0),
    };
    let state = repo.state();
    let mut result = json!({"branch":branch,"ahead":ahead,"behind":behind,"upstream":upstream.as_ref().and_then(|b|b.name().ok().flatten()),"hasRemote":!repo.remotes()?.is_empty(),"staged":[],"unstaged":[],"untracked":[],"conflicted":[],"isMergeInProgress":state==RepositoryState::Merge,"isRebaseInProgress":matches!(state,RepositoryState::Rebase|RepositoryState::RebaseInteractive|RepositoryState::RebaseMerge)});
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true);
    let entries = repo.statuses(Some(&mut opts))?;
    ensure!(entries.len() <= 10000, "Git 变更文件过多");
    let index = repo.index()?;
    for item in entries.iter() {
        let Some(path) = item.path() else {
            continue;
        };
        if valid(Path::new(path)).is_err() {
            continue;
        }
        let s = item.status();
        let version = if s.intersects(
            Status::WT_NEW | Status::WT_DELETED | Status::WT_MODIFIED | Status::WT_TYPECHANGE,
        ) {
            discard::version(root, &req.path, &index, Path::new(path)).ok()
        } else {
            None
        };
        let mut add = |key: &str, status: &str| {
            result[key]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":path,"staged":key=="staged","status":status,"version":version}))
        };
        if s.is_conflicted() {
            add("conflicted", "conflicted");
            continue;
        }
        if s.is_index_new() {
            add("staged", "added");
        } else if s.is_index_deleted() {
            add("staged", "deleted");
        } else if s.intersects(Status::INDEX_MODIFIED | Status::INDEX_TYPECHANGE) {
            add("staged", "modified");
        }
        if s.is_wt_new() {
            add("untracked", "untracked");
        } else if s.is_wt_deleted() {
            add("unstaged", "deleted");
        } else if s.intersects(Status::WT_MODIFIED | Status::WT_TYPECHANGE) {
            add("unstaged", "modified");
        }
    }
    Ok(result)
}

fn diff(repo: &Repository, root: &Dir, req: &Request) -> Result<Value> {
    let path = req.target.as_deref().ok_or_else(denied)?;
    valid(path)?;
    crate::confined_git::file_diff(
        repo,
        path,
        req.content.as_deref() == Some("staged"),
        2 << 20,
        || {
            let file = req.path.join(path);
            let mut data = vec![];
            if let Some(m) = stat(root, &file)? {
                ensure!(m.is_file() && m.len() <= 2 << 20, "无法读取文件或文件过大");
                let f = root.open(file)?;
                #[cfg(unix)]
                {
                    use cap_std::fs::MetadataExt;
                    ensure!(f.metadata()?.nlink() == 1, "不能读取硬链接");
                }
                f.take((2 << 20) + 1).read_to_end(&mut data)?;
            }
            Ok(data)
        },
    )
}

fn update_index(repo: &Repository, root: &Dir, req: &Request) -> Result<Value> {
    let mut index = repo.index()?;
    let tree = head_tree(repo)?;
    let paths = req.paths.as_ref().ok_or_else(denied)?;
    ensure!(
        !paths.is_empty() && paths.len() <= 10000,
        "暂存文件列表无效"
    );
    for path in paths {
        valid(path)?;
        if req.action == "git:stageFiles" {
            if let Some(m) = stat(root, &req.path.join(path))? {
                ensure!(m.is_file(), "只能暂存普通文件");
                #[cfg(unix)]
                {
                    use cap_std::fs::MetadataExt;
                    ensure!(m.nlink() == 1, "不能暂存硬链接");
                }
                ensure!(
                    index.get_path(path, 0).is_some() || !repo.status_should_ignore(path)?,
                    "文件已被忽略"
                );
                index.add_path(path)?;
            } else {
                index.remove_path(path)?;
            }
        } else if let Some(old) = entry(tree.as_ref(), path)? {
            let mut e = index.get_path(path, 0).unwrap_or_else(|| git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: old.id(),
                flags: 0,
                flags_extended: 0,
                path: path.to_string_lossy().replace('\\', "/").into_bytes(),
            });
            e.mode = old.filemode() as u32;
            e.id = old.id();
            e.mtime = git2::IndexTime::new(0, 0);
            e.ctime = git2::IndexTime::new(0, 0);
            index.add(&e)?;
        } else {
            index.remove_path(path)?;
        }
    }
    index.write()?;
    Ok(Value::Null)
}

pub(super) fn run(root: &Dir, req: &Request) -> Result<Value> {
    if req.action == "git:getTree" {
        return tree(root, req);
    }
    let path = req.project_dir.join(&req.path);
    ensure!(path.canonicalize()? == path, "仓库路径无效");
    if !path.join(".git").try_exists()? {
        match req.action.as_str() {
            "git:getGitStatus" | "git:getCurrentBranchName" | "git:getHeadCommit" => {
                return Ok(Value::Null)
            }
            "git:listBranches" => return Ok(json!({"branches":[],"detached":false})),
            "git:stashList" => return Ok(json!([])),
            "git:ensureGitRepo" => {
                Repository::init_opts(
                    &path,
                    git2::RepositoryInitOptions::new()
                        .no_reinit(true)
                        .external_template(false),
                )?;
            }
            _ => bail!("当前目录没有 Git 仓库"),
        }
    }
    let mut repo = open_confined_repository(&path)?;
    match req.action.as_str() {
        "git:ensureGitRepo" => Ok(Value::Null),
        "git:listBranches" => {
            crate::confined_git::branches(&repo, req.content.as_deref() == Some("remote"))
        }
        action if action.starts_with("git:stash") => {
            refs::stash(&mut repo, action, req.content.as_deref())
        }
        "git:getGitStatus" => status(&repo, root, req),
        "git:discardChanges" => discard::restore(&repo, root, req, items::recycle),
        "git:commitChanges" => {
            git_commit::commit(&repo, req.content.as_deref().ok_or_else(denied)?)
        }
        "git:undoLastCommit" => git_commit::undo(&repo),
        "git:setGitConfig" => {
            git_commit::set_author(&repo, req.content.as_deref().ok_or_else(denied)?)
        }
        "git:getFileDiff" => diff(&repo, root, req),
        "git:stageFiles" | "git:unstageFiles" => update_index(&repo, root, req),
        "git:getCurrentBranchName" => Ok(status(&repo, root, req)?["branch"].take()),
        "git:getHeadCommit" => Ok(json!(repo
            .head()
            .ok()
            .and_then(|h| h.target())
            .map(|id| id.to_string()))),
        "git:getCommitFileList" | "git:getCommitFileDiff" => {
            let target = if req.action == "git:getCommitFileDiff" {
                Some(req.target.as_deref().ok_or_else(denied)?)
            } else {
                None
            };
            crate::confined_git::history::commit_files(
                &repo,
                req.content.as_deref().ok_or_else(denied)?,
                target,
                req.paths
                    .as_deref()
                    .and_then(|v| v.first())
                    .map(PathBuf::as_path),
            )
        }
        "git:getCommitHistory" => {
            let (limit, skip) = serde_json::from_str(req.content.as_deref().unwrap_or("[20,0]"))?;
            crate::confined_git::history::history(&repo, limit, skip)
        }
        _ => bail!("当前不支持该 Git 操作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deck_git_preserves_head_index_and_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dir = Dir::open_ambient_dir(&base, ambient_authority()).unwrap();
        dir.create_dir("demo").unwrap();
        let op = |action: &str, content: &str, path: &str| {
            let r:Request=serde_json::from_value(json!({"projectDir":base,"action":format!("git:{action}"),"path":if action=="getTree"{""}else{"demo"},"target":path,"paths":[path],"content":content})).unwrap();
            execute(&dir, &r)
        };
        assert_eq!(op("getGitStatus", "", "").unwrap(), Value::Null);
        op("ensureGitRepo", "", "").unwrap();
        assert_eq!(op("getTree", "", "").unwrap()["roots"][0]["name"], "demo");
        dir.write("demo/f", "one").unwrap();
        op("stageFiles", "", "f").unwrap();
        assert_eq!(op("getFileDiff", "staged", "f").unwrap()["before"], "");
        let repo = open_confined_repository(&base.join("demo")).unwrap();
        assert!(op(
            "setGitConfig",
            r#"["Tester","test@example.com","global"]"#,
            ""
        )
        .is_err());
        op(
            "setGitConfig",
            r#"["Tester","test@example.com","local"]"#,
            "",
        )
        .unwrap();
        let mut config = repo.config().unwrap();
        config.set_bool("commit.gpgsign", true).unwrap();
        assert!(op("commitChanges", "first", "").is_err());
        config.set_bool("commit.gpgsign", false).unwrap();
        config.set_str("core.hooksPath", ".git/hooks").unwrap();
        let hook = repo.path().join("hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "exit 1").unwrap();
        assert!(op("commitChanges", "first", "").is_err());
        std::fs::remove_file(hook).unwrap();
        assert!(op("commitChanges", "  ", "").is_err());
        let first = op("commitChanges", "first", "").unwrap();
        assert!(op("commitChanges", "duplicate", "").is_err());
        assert!(op("undoLastCommit", "", "").is_err());
        let hash = repo.head().unwrap().target().unwrap().to_string();
        assert_eq!(first["hash"], hash);
        assert_eq!(
            repo.head()
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .author()
                .name(),
            Some("Tester")
        );
        let files = op("getCommitFileList", &hash, "f").unwrap();
        assert_eq!(files[0]["additions"], 1);
        assert_eq!(files[0]["path"], "f");
        let contents = op("getCommitFileDiff", &hash, "f").unwrap();
        assert_eq!(contents["original"], "");
        assert_eq!(contents["modified"], "one");
        assert!(op("getCommitFileDiff", &hash, "../x").is_err());
        dir.write("demo/f", "two").unwrap();
        op("stageFiles", "", "f").unwrap();
        dir.write("demo/f", "three").unwrap();
        let prompt = git_commit::message_prompt(&base, Path::new("demo")).unwrap();
        assert!(prompt.contains("+two") && !prompt.contains("three"));
        assert!(git_commit::message_prompt(&base, Path::new("../demo")).is_err());
        let status = op("getGitStatus", "", "").unwrap();
        assert_eq!(status["staged"][0]["path"], "f");
        assert_eq!(status["unstaged"][0]["path"], "f");
        let staged = op("getFileDiff", "staged", "f").unwrap();
        assert_eq!(staged["before"], "one");
        assert_eq!(staged["after"], "two");
        let unstaged = op("getFileDiff", "unstaged", "f").unwrap();
        assert_eq!(unstaged["before"], "two");
        assert_eq!(unstaged["after"], "three");
        op("commitChanges", "second\n\nbody", "").unwrap();
        assert_eq!(op("getFileDiff", "staged", "f").unwrap()["before"], "two");
        assert_eq!(dir.read_to_string("demo/f").unwrap(), "three");
        assert_eq!(
            op("undoLastCommit", "", "").unwrap()["message"],
            "second\n\nbody"
        );
        assert_eq!(op("getFileDiff", "staged", "f").unwrap(), staged);
        op("unstageFiles", "", "f").unwrap();
        assert_eq!(op("getFileDiff", "unstaged", "f").unwrap()["before"], "one");
        assert_eq!(dir.read_to_string("demo/f").unwrap(), "three");
        assert_eq!(
            op("getCommitHistory", "[1,0]", "").unwrap()[0]["message"],
            "first"
        );
        assert!(op("stageFiles", "", "../outside").is_err());
        assert!(op("getFileDiff", "unstaged", ".git/config").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("demo/f"), base.join("demo/link")).unwrap();
            assert!(op("stageFiles", "", "link").is_err());
            assert!(op("getFileDiff", "unstaged", "link").is_err());
        }
    }
}
