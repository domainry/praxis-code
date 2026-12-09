use anyhow::{anyhow, Result};
use praxis_protocol::{
    WorkspaceGitChange, WorkspaceGitStatus, WorkspacePullRequest, WorkspacePullRequestStatus,
};
use serde::Deserialize;
use tokio::process::Command;

const MAX_OBSERVED_CHANGES: usize = 2000;
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GithubPullRequest {
    number: u64,
    title: String,
    state: String,
    url: String,
    is_draft: bool,
    head_ref_name: String,
    base_ref_name: String,
}

pub(crate) async fn collect_workspace_git_status(
    workspace_path: &std::path::Path,
) -> Result<WorkspaceGitStatus> {
    let status = git(
        workspace_path,
        &["status", "--porcelain=v1", "-b", "--untracked-files=all"],
    )
    .await?;
    if !status.status.success() {
        return Err(git_error(&status.stderr));
    }
    let text = String::from_utf8_lossy(&status.stdout);
    let mut lines = text.lines();
    let branch = lines
        .next()
        .and_then(|line| line.strip_prefix("## "))
        .map(|line| line.split("...").next().unwrap_or(line).to_string());
    let changes = lines
        .take(MAX_OBSERVED_CHANGES)
        .filter_map(|line| {
            let (status, path) = line.split_at_checked(2)?;
            let path = path.strip_prefix(' ')?;
            Some(WorkspaceGitChange {
                status: status.to_string(),
                path: path.to_string(),
            })
        })
        .collect();
    let head = optional_git_value(workspace_path, &["rev-parse", "--verify", "HEAD"]).await?;
    let remote_url = optional_git_value(workspace_path, &["remote", "get-url", "origin"])
        .await?
        .and_then(|value| public_remote_url(&value));
    Ok(WorkspaceGitStatus {
        branch,
        head,
        remote_url,
        changes,
    })
}

pub(crate) async fn collect_workspace_pull_request_status(
    workspace_path: &std::path::Path,
) -> Result<WorkspacePullRequestStatus> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        Command::new("gh")
            .args([
                "pr",
                "view",
                "--json",
                "number,title,state,url,isDraft,headRefName,baseRefName",
            ])
            .current_dir(workspace_path)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow!("pull request lookup timed out"))??;
    if !output.status.success() {
        return Ok(WorkspacePullRequestStatus {
            provider: "github".to_string(),
            pull_request: None,
            message: Some("No accessible GitHub pull request was observed".to_string()),
        });
    }
    let pull_request: GithubPullRequest = serde_json::from_slice(&output.stdout)?;
    Ok(WorkspacePullRequestStatus {
        provider: "github".to_string(),
        pull_request: Some(WorkspacePullRequest {
            number: pull_request.number,
            title: pull_request.title,
            state: pull_request.state,
            url: pull_request.url,
            is_draft: pull_request.is_draft,
            head_ref_name: pull_request.head_ref_name,
            base_ref_name: pull_request.base_ref_name,
        }),
        message: None,
    })
}

async fn git(workspace_path: &std::path::Path, arguments: &[&str]) -> Result<std::process::Output> {
    Ok(Command::new("git")
        .arg("-C")
        .arg(workspace_path)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await?)
}

async fn optional_git_value(
    workspace_path: &std::path::Path,
    arguments: &[&str],
) -> Result<Option<String>> {
    let output = git(workspace_path, arguments).await?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!value.is_empty()).then_some(value))
}

fn git_error(_stderr: &[u8]) -> anyhow::Error {
    anyhow!("workspace Git status is unavailable")
}

fn public_remote_url(value: &str) -> Option<String> {
    let mut remote = url::Url::parse(value.trim()).ok()?;
    if !matches!(remote.scheme(), "http" | "https" | "git" | "ssh") || remote.host().is_none() {
        return None;
    }
    remote.set_username("").ok()?;
    remote.set_password(None).ok()?;
    remote.set_query(None);
    remote.set_fragment(None);
    Some(remote.into())
}

#[cfg(test)]
mod tests {
    use super::public_remote_url;

    #[test]
    fn public_remote_url_removes_credentials_query_and_fragment() {
        assert_eq!(
            public_remote_url(
                "https://private-user:provider-token@example.test/owner/repository.git?access_token=secret#fragment"
            )
            .as_deref(),
            Some("https://example.test/owner/repository.git")
        );
        assert_eq!(
            public_remote_url("ssh://git:secret@example.test/owner/repository.git").as_deref(),
            Some("ssh://example.test/owner/repository.git")
        );
    }

    #[test]
    fn public_remote_url_omits_local_and_ambiguous_remote_syntax() {
        assert_eq!(public_remote_url("/workspace/another-repository"), None);
        assert_eq!(
            public_remote_url("git@example.test:owner/repository.git"),
            None
        );
        assert_eq!(public_remote_url("file:///workspace/repository"), None);
    }
}
