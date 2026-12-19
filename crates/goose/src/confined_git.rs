pub(crate) mod history;
use anyhow::{anyhow, ensure, Result};
use git2::{BranchType, ErrorCode, Repository, RepositoryOpenFlags};
use serde_json::{json, Value};
use std::path::Path;
fn ensure_local_object_database(git_directory: &Path) -> Result<()> {
    for forbidden in [
        git_directory.join("commondir"),
        git_directory.join("objects/info/alternates"),
    ] {
        match std::fs::symlink_metadata(forbidden) {
            Ok(_) => return Err(anyhow!("workspace Git repository is unavailable")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(anyhow!("workspace Git repository is unavailable")),
        }
    }

    let objects = git_directory.join("objects");
    let metadata = std::fs::symlink_metadata(&objects)
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "workspace Git repository is unavailable"
    );
    let canonical_objects = objects
        .canonicalize()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure!(
        canonical_objects.parent() == Some(git_directory),
        "workspace Git repository is unavailable"
    );
    Ok(())
}

fn load_confined_object_database(repository: &Repository, git_directory: &Path) -> Result<()> {
    ensure_local_object_database(git_directory)?;
    repository
        .odb()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure_local_object_database(git_directory)
}

pub(crate) fn open_confined_repository(workspace_path: &Path) -> Result<Repository> {
    let workspace = workspace_path
        .canonicalize()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    let dot_git = workspace.join(".git");
    let dot_git_metadata = std::fs::symlink_metadata(&dot_git)
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure!(
        dot_git_metadata.is_dir() && !dot_git_metadata.file_type().is_symlink(),
        "workspace Git repository is unavailable"
    );
    let git_directory = dot_git
        .canonicalize()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure!(
        git_directory.parent() == Some(workspace.as_path()),
        "workspace Git repository is unavailable"
    );
    ensure_local_object_database(&git_directory)?;
    let repository = Repository::open_ext(
        &workspace,
        RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&std::ffi::OsStr>(),
    )
    .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    let repository_directory = repository
        .path()
        .canonicalize()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    let work_directory = repository
        .workdir()
        .ok_or_else(|| anyhow!("workspace Git repository is unavailable"))?
        .canonicalize()
        .map_err(|_| anyhow!("workspace Git repository is unavailable"))?;
    ensure!(
        !repository.is_bare()
            && repository_directory == git_directory
            && work_directory == workspace,
        "workspace Git repository is unavailable"
    );
    load_confined_object_database(&repository, &git_directory)?;
    Ok(repository)
}

pub(crate) fn branches(repo: &Repository, remote: bool) -> Result<Value> {
    let mut rows = Vec::new();
    for pair in repo.branches(if remote {
        None
    } else {
        Some(BranchType::Local)
    })? {
        let (branch, kind) = pair?;
        if branch.get().symbolic_target().is_some() {
            continue;
        }
        let Some(name) = branch.name()? else { continue };
        let local = kind == BranchType::Local;
        if !local
            && name
                .split_once('/')
                .is_some_and(|(_, short)| repo.find_branch(short, BranchType::Local).is_ok())
        {
            continue;
        }
        let c = branch.get().peel_to_commit()?;
        let current = branch.is_head();
        rows.push(json!({"name":name,"refType":if local{"local"}else{"remote"},"isCurrent":current,"hasWorktree":current,
            "lastCommitDate":chrono::DateTime::from_timestamp(c.time().seconds(),0),"lastCommitAuthor":c.author().name().unwrap_or_default(),
            "lastCommitMessage":c.summary().unwrap_or_default(),"fullHash":c.id().to_string()}));
    }
    rows.sort_by_key(|r| {
        (
            r["isCurrent"] != true,
            r["refType"] != "local",
            std::cmp::Reverse(r["lastCommitDate"].to_string()),
            r["name"].to_string(),
        )
    });
    let detached = repo.head_detached()?;
    let mut result = json!({"branches":rows,"detached":detached});
    if detached {
        let hash = repo.head()?.peel_to_commit()?.id().to_string();
        result["head"] = json!({"shortHash":&hash[..7],"fullHash":hash});
    }
    Ok(result)
}

pub(crate) fn head_tree(repo: &Repository) -> Result<Option<git2::Tree<'_>>> {
    match repo.head() {
        Ok(head) => Ok(Some(head.peel_to_tree()?)),
        Err(e) if e.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub(crate) fn entry(
    tree: Option<&git2::Tree>,
    path: &Path,
) -> Result<Option<git2::TreeEntry<'static>>> {
    match tree.map(|t| t.get_path(path)).transpose() {
        Ok(e) => Ok(e),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn file_diff(
    repo: &Repository,
    path: &Path,
    staged: bool,
    max_bytes: usize,
    read_worktree: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Value> {
    let blob = |id: Option<git2::Oid>| -> Result<Vec<u8>> {
        let Some(id) = id else { return Ok(vec![]) };
        let b = repo.find_blob(id)?;
        ensure!(b.size() <= max_bytes, "文件过大");
        Ok(b.content().to_vec())
    };
    let index = blob(repo.index()?.get_path(path, 0).map(|e| e.id))?;
    let (before, after) = if staged {
        (
            blob(entry(head_tree(repo)?.as_ref(), path)?.map(|e| e.id()))?,
            index,
        )
    } else {
        let data = read_worktree()?;
        ensure!(data.len() <= max_bytes, "文件过大");
        (index, data)
    };
    let binary = [&before, &after]
        .iter()
        .any(|v| v.contains(&0) || std::str::from_utf8(v).is_err());
    let text = |data| {
        if binary {
            String::new()
        } else {
            String::from_utf8(data).unwrap_or_default()
        }
    };
    Ok(json!({"path":path,"before":text(before),"after":text(after),"isBinary":binary}))
}
