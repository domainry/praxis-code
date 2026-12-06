use anyhow::{anyhow, Result};
use domainry_code_protocol::{
    WorkspaceGitChange, WorkspaceGitStatus, WorkspacePullRequest, WorkspacePullRequestStatus,
};
use serde::Deserialize;
use tokio::process::Command;

const MAX_OBSERVED_CHANGES: usize = 2000;
const MAX_ERROR_BYTES: usize = 64 * 1024;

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

pub(crate) async fn collect_workspace_git_status() -> Result<WorkspaceGitStatus> {
    let status = git(&["status", "--porcelain=v1", "-b", "--untracked-files=all"]).await?;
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
    let head = optional_git_value(&["rev-parse", "--verify", "HEAD"]).await?;
    let remote_url = optional_git_value(&["remote", "get-url", "origin"]).await?;
    Ok(WorkspaceGitStatus {
        branch,
        head,
        remote_url,
        changes,
    })
}

pub(crate) async fn collect_workspace_pull_request_status() -> Result<WorkspacePullRequestStatus> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        Command::new("gh")
            .args([
                "pr",
                "view",
                "--json",
                "number,title,state,url,isDraft,headRefName,baseRefName",
            ])
            .current_dir(domainry_code_protocol::RUNTIME_WORKSPACE_PATH)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow!("pull request lookup timed out"))??;
    if !output.status.success() {
        let message = bounded_error(&output.stderr);
        return Ok(WorkspacePullRequestStatus {
            provider: "github".to_string(),
            pull_request: None,
            message: Some(if message.trim().is_empty() {
                "Current branch has no GitHub pull request".to_string()
            } else {
                message.trim().to_string()
            }),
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

async fn git(arguments: &[&str]) -> Result<std::process::Output> {
    Ok(Command::new("git")
        .arg("-C")
        .arg(domainry_code_protocol::RUNTIME_WORKSPACE_PATH)
        .args(arguments)
        .kill_on_drop(true)
        .output()
        .await?)
}

async fn optional_git_value(arguments: &[&str]) -> Result<Option<String>> {
    let output = git(arguments).await?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!value.is_empty()).then_some(value))
}

fn git_error(stderr: &[u8]) -> anyhow::Error {
    let message = bounded_error(stderr);
    anyhow!(if message.trim().is_empty() {
        "workspace is not a Git repository".to_string()
    } else {
        message.trim().to_string()
    })
}

fn bounded_error(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_ERROR_BYTES)]).into_owned()
}
