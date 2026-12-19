use crate::confined_git::open_confined_repository;
use anyhow::{anyhow, ensure, Result};
use git2::{DiffFormat, DiffOptions, ErrorCode, Repository, Status, StatusOptions};
use praxis_protocol::{
    WorkspaceDiff, WorkspaceGitChange, WorkspaceGitStatus, WorkspacePullRequestStatus,
};
use std::path::{Component, Path};

const MAX_OBSERVED_CHANGES: usize = 2000;
const MAX_DIFF_BYTES: usize = 1024 * 1024;
const MAX_DIFF_FILE_BYTES: i64 = 512 * 1024;
const RUNTIME_PRIVATE_DIRECTORY: &str = ".praxis";

async fn has_repository(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path.join(".git")).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure!(
                tokio::fs::metadata(path).await?.is_dir(),
                "project directory is unavailable"
            );
            Ok(false)
        }
        Err(error) => Err(error.into()),
        Ok(_) => Ok(true),
    }
}

pub(crate) async fn project_git_branches(path: &Path, remote: bool) -> Result<serde_json::Value> {
    if !has_repository(path).await? {
        return Ok(serde_json::json!({"branches":[],"detached":false}));
    }
    let root = path.to_owned();
    tokio::task::spawn_blocking(move || {
        crate::confined_git::branches(&open_confined_repository(&root)?, remote)
    })
    .await?
}

pub(crate) async fn project_git_status(path: &Path) -> Result<Option<WorkspaceGitStatus>> {
    if has_repository(path).await? {
        collect_workspace_git_status(path).await.map(Some)
    } else {
        Ok(None)
    }
}

pub(crate) async fn collect_workspace_git_status(
    workspace_path: &Path,
) -> Result<WorkspaceGitStatus> {
    let workspace_path = workspace_path.to_path_buf();
    tokio::task::spawn_blocking(move || collect_workspace_git_status_blocking(&workspace_path))
        .await
        .map_err(|_| anyhow!("workspace Git status task failed"))?
}

pub(crate) async fn collect_workspace_diff(workspace_path: &Path) -> Result<WorkspaceDiff> {
    let workspace_path = workspace_path.to_path_buf();
    tokio::task::spawn_blocking(move || collect_workspace_diff_blocking(&workspace_path))
        .await
        .map_err(|_| anyhow!("workspace Git diff task failed"))?
}

pub(crate) async fn collect_workspace_pull_request_status(
    _workspace_path: &Path,
) -> Result<WorkspacePullRequestStatus> {
    Ok(WorkspacePullRequestStatus {
        provider: "github".to_string(),
        pull_request: None,
        message: Some(
            "Pull request observation requires an authorized repository Broker".to_string(),
        ),
    })
}

fn collect_workspace_git_status_blocking(workspace_path: &Path) -> Result<WorkspaceGitStatus> {
    let repository = open_confined_repository(workspace_path)?;
    let (branch, head) = repository_head(&repository)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .include_unmodified(false)
        .exclude_submodules(true)
        .sort_case_sensitively(true)
        .update_index(false);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|_| anyhow!("workspace Git status is unavailable"))?;
    let mut changes = Vec::new();
    for entry in statuses.iter() {
        let path = std::str::from_utf8(entry.path_bytes())
            .map_err(|_| anyhow!("workspace Git status is unavailable"))?;
        match workspace_path_visibility(Path::new(path)) {
            Some(false) => continue,
            Some(true) => {}
            None => return Err(anyhow!("workspace Git status is unavailable")),
        }
        ensure!(
            changes.len() < MAX_OBSERVED_CHANGES,
            "workspace Git status exceeds the observation limit"
        );
        changes.push(WorkspaceGitChange {
            status: porcelain_status(entry.status()),
            path: path.to_string(),
        });
    }
    Ok(WorkspaceGitStatus {
        branch,
        head,
        remote_url: None,
        changes,
    })
}

fn collect_workspace_diff_blocking(workspace_path: &Path) -> Result<WorkspaceDiff> {
    let repository = open_confined_repository(workspace_path)?;
    let head_tree = match repository.head() {
        Ok(reference) => Some(
            reference
                .peel_to_tree()
                .map_err(|_| anyhow!("workspace Git diff is unavailable"))?,
        ),
        Err(error)
            if error.code() == ErrorCode::UnbornBranch
                && repository.is_empty().unwrap_or(false) =>
        {
            None
        }
        Err(_) => return Err(anyhow!("workspace Git diff is unavailable")),
    };
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .include_typechange(true)
        .ignore_submodules(true)
        .show_binary(true)
        .update_index(false)
        .max_size(MAX_DIFF_FILE_BYTES);
    let diff = repository
        .diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut options))
        .map_err(|_| anyhow!("workspace Git diff is unavailable"))?;
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut invalid_path = false;
    let print_result = diff.print(DiffFormat::Patch, |delta, _, line| {
        match diff_delta_is_public(&delta) {
            Some(false) => return true,
            Some(true) => {}
            None => {
                invalid_path = true;
                return false;
            }
        }
        if truncated {
            return false;
        }
        // libgit2 supplies the hunk marker separately from the line bytes.
        if matches!(line.origin(), '+' | '-' | ' ') {
            if bytes.len() == MAX_DIFF_BYTES {
                truncated = true;
                return false;
            }
            bytes.push(line.origin() as u8);
        }
        let content = line.content();
        let remaining = MAX_DIFF_BYTES.saturating_sub(bytes.len());
        if content.len() > remaining {
            bytes.extend_from_slice(&content[..remaining]);
            truncated = true;
            return false;
        }
        bytes.extend_from_slice(content);
        true
    });
    ensure!(!invalid_path, "workspace Git diff is unavailable");
    if let Err(_error) = print_result {
        if !truncated {
            return Err(anyhow!("workspace Git diff is unavailable"));
        }
    }
    let patch =
        String::from_utf8(bytes).map_err(|_| anyhow!("workspace Git diff is unavailable"))?;
    Ok(WorkspaceDiff { patch, truncated })
}

fn repository_head(repository: &Repository) -> Result<(Option<String>, Option<String>)> {
    let head = match repository.head() {
        Ok(head) => head,
        Err(error)
            if error.code() == ErrorCode::UnbornBranch
                && repository.is_empty().unwrap_or(false) =>
        {
            return Ok((None, None));
        }
        Err(_) => return Err(anyhow!("workspace Git status is unavailable")),
    };
    let branch = if head.is_branch() {
        Some(
            head.shorthand()
                .ok_or_else(|| anyhow!("workspace Git status is unavailable"))?
                .to_string(),
        )
    } else {
        None
    };
    let oid = head
        .target()
        .or_else(|| head.peel_to_commit().ok().map(|commit| commit.id()))
        .ok_or_else(|| anyhow!("workspace Git status is unavailable"))?;
    Ok((branch, Some(oid.to_string())))
}

fn porcelain_status(status: Status) -> String {
    if status.contains(Status::CONFLICTED) {
        return "UU".to_string();
    }
    let mut index = if status.contains(Status::INDEX_NEW) {
        'A'
    } else if status.contains(Status::INDEX_MODIFIED) {
        'M'
    } else if status.contains(Status::INDEX_DELETED) {
        'D'
    } else if status.contains(Status::INDEX_RENAMED) {
        'R'
    } else if status.contains(Status::INDEX_TYPECHANGE) {
        'T'
    } else {
        ' '
    };
    let worktree = if status.contains(Status::WT_NEW) {
        if index == ' ' {
            index = '?';
        }
        '?'
    } else if status.contains(Status::WT_MODIFIED) {
        'M'
    } else if status.contains(Status::WT_DELETED) {
        'D'
    } else if status.contains(Status::WT_RENAMED) {
        'R'
    } else if status.contains(Status::WT_TYPECHANGE) {
        'T'
    } else if status.contains(Status::WT_UNREADABLE) {
        '!'
    } else {
        ' '
    };
    format!("{index}{worktree}")
}

fn diff_delta_is_public(delta: &git2::DiffDelta<'_>) -> Option<bool> {
    let paths = [delta.old_file().path(), delta.new_file().path()];
    let mut observed_path = false;
    for path in paths.into_iter().flatten() {
        observed_path = true;
        match workspace_path_visibility(path) {
            Some(false) => return Some(false),
            Some(true) => {}
            None => return None,
        }
    }
    observed_path.then_some(true)
}

fn workspace_path_visibility(path: &Path) -> Option<bool> {
    let mut components = path.components();
    let Component::Normal(first) = components.next()? else {
        return None;
    };
    if !components.all(|component| matches!(component, Component::Normal(_))) {
        return None;
    }
    Some(first != std::ffi::OsStr::new(RUNTIME_PRIVATE_DIRECTORY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_project_does_not_inherit_parent_git_or_mask_broken_repositories() {
        let parent = tempfile::tempdir().unwrap();
        Repository::init(parent.path()).unwrap();
        let project = parent.path().join("独立目录");
        assert!(project_git_status(&project).await.is_err());
        std::fs::create_dir(&project).unwrap();
        assert!(project_git_status(&project).await.unwrap().is_none());
        assert_eq!(
            project_git_branches(&project, true).await.unwrap()["branches"],
            serde_json::json!([])
        );
        std::fs::write(project.join(".git"), "gitdir: ../.git").unwrap();
        assert!(project_git_status(&project).await.is_err());
        assert!(project_git_branches(&project, true).await.is_err());
        std::fs::remove_file(project.join(".git")).unwrap();
        Repository::init(&project).unwrap();
        assert!(project_git_status(&project).await.unwrap().is_some());
        let repo = Repository::open(&project).unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();
        let tree = repo
            .find_tree(repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        let id = repo
            .commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
            .unwrap();
        repo.reference("refs/remotes/origin/other", id, false, "fixture")
            .unwrap();
        let branches = project_git_branches(&project, true).await.unwrap();
        assert_eq!(branches["branches"][0]["isCurrent"], true);
        assert_eq!(branches["branches"][1]["name"], "origin/other");
        assert_eq!(
            project_git_branches(&project, false).await.unwrap()["branches"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn porcelain_status_preserves_index_and_worktree_columns() {
        assert_eq!(porcelain_status(Status::INDEX_NEW), "A ");
        assert_eq!(porcelain_status(Status::WT_NEW), "??");
        assert_eq!(
            porcelain_status(Status::INDEX_MODIFIED | Status::WT_DELETED),
            "MD"
        );
        assert_eq!(porcelain_status(Status::CONFLICTED), "UU");
    }

    #[test]
    fn runtime_private_paths_are_not_git_facts() {
        assert_eq!(
            workspace_path_visibility(Path::new(".praxis/state/db")),
            Some(false)
        );
        assert_eq!(
            workspace_path_visibility(Path::new("src/main.rs")),
            Some(true)
        );
        assert_eq!(
            workspace_path_visibility(Path::new("nested/.praxis/file")),
            Some(true)
        );
        assert_eq!(workspace_path_visibility(Path::new("../state.db")), None);
        assert_eq!(workspace_path_visibility(Path::new("")), None);
    }

    #[test]
    fn workspace_diff_preserves_unified_hunk_markers() {
        let workspace = tempfile::tempdir().unwrap();
        let repo = Repository::init(workspace.path()).unwrap();
        let file = workspace.path().join("demo");
        std::fs::write(&file, "same\nold\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("demo")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(Some("HEAD"), &author, &author, "base", &tree, &[])
            .unwrap();
        std::fs::write(file, "same\nnew\n").unwrap();
        let diff = collect_workspace_diff_blocking(workspace.path()).unwrap();
        assert!(diff.patch.contains("\n same\n-old\n+new\n"));
    }

    #[test]
    fn repository_rejects_external_object_databases() {
        let workspace = tempfile::tempdir().unwrap();
        Repository::init(workspace.path()).unwrap();
        let alternates = workspace.path().join(".git/objects/info/alternates");
        std::fs::write(&alternates, b"/tmp/external-objects\n").unwrap();

        let error = match open_confined_repository(workspace.path()) {
            Ok(_) => panic!("alternate object database must be rejected"),
            Err(error) => error,
        };

        assert_eq!(error.to_string(), "workspace Git repository is unavailable");
    }

    #[cfg(unix)]
    #[test]
    fn git_status_rejects_non_utf8_paths_instead_of_hiding_them() {
        use std::os::unix::ffi::OsStringExt;

        let workspace = tempfile::tempdir().unwrap();
        Repository::init(workspace.path()).unwrap();
        let invalid_name = std::ffi::OsString::from_vec(vec![b'f', 0x80]);
        if let Err(error) = std::fs::write(workspace.path().join(invalid_name), b"content") {
            if error.raw_os_error() == Some(libc::EILSEQ) {
                return;
            }
            panic!("unexpected error creating non-utf8 test file: {error}");
        }

        let error = collect_workspace_git_status_blocking(workspace.path()).unwrap_err();

        assert_eq!(error.to_string(), "workspace Git status is unavailable");
    }

    #[test]
    fn runtime_git_facts_do_not_spawn_git_or_github_cli() {
        let production_source = include_str!("praxis_workspace.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();

        assert!(!production_source.contains("Command::new"));
        assert!(!production_source.contains("gh pr"));
    }
}
