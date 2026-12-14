use anyhow::Result;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tracing::{debug, info, warn};

use crate::subprocess::SubprocessExt;

use crate::agents::types::SuccessCheck;

pub async fn execute_success_checks_with_timeout(
    checks: &[SuccessCheck],
    timeout: Duration,
) -> Result<bool> {
    for check in checks {
        match check {
            SuccessCheck::Shell { command } => {
                let result = execute_shell_command(command, timeout).await?;
                if !result.status.success() {
                    warn!("Success check failed");
                    return Ok(false);
                }
                info!("Success check passed");
            }
        }
    }
    Ok(true)
}

/// Execute a shell command with cross-platform compatibility and mandatory timeout
pub(crate) async fn execute_shell_command(
    command: &str,
    timeout: std::time::Duration,
) -> Result<std::process::Output> {
    debug!(
        timeout_seconds = timeout.as_secs(),
        "Executing shell command"
    );

    let future = async {
        let mut cmd = if cfg!(target_os = "windows") {
            let mut cmd = Command::new("cmd");
            cmd.scrub_inherited_sensitive_environment();
            cmd.args(["/C", command]);
            cmd.env("GOOSE_TERMINAL", "1");
            cmd.env("AGENT", "goose");
            cmd
        } else {
            let mut cmd = Command::new("sh");
            cmd.scrub_inherited_sensitive_environment();
            cmd.args(["-c", command]);
            cmd.env("GOOSE_TERMINAL", "1");
            cmd.env("AGENT", "goose");
            cmd
        };

        cmd.set_no_window();

        let mut child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let status = child.wait().await?;
        let output = std::process::Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };

        debug!(success = output.status.success(), "Shell command completed");

        Ok(output)
    };

    match tokio::time::timeout(timeout, future).await {
        Ok(result) => result,
        Err(_) => {
            warn!("Shell command timed out");
            Err(anyhow::anyhow!("Shell command timed out"))
        }
    }
}

pub async fn execute_on_failure_command_with_timeout(
    command: &str,
    timeout: Duration,
) -> Result<()> {
    info!(
        timeout_seconds = timeout.as_secs(),
        "Executing on_failure command"
    );

    let output = match execute_shell_command(command, timeout).await {
        Ok(output) => output,
        Err(error) => {
            if error.to_string().contains("timed out") {
                warn!("On_failure command timed out");
                return Err(anyhow::anyhow!("On_failure command timed out"));
            } else {
                warn!("On_failure command execution failed");
                return Err(anyhow::anyhow!("On_failure command execution failed"));
            }
        }
    };

    if !output.status.success() {
        warn!("On_failure command returned an unsuccessful status");
        return Err(anyhow::anyhow!(
            "On_failure command returned an unsuccessful status"
        ));
    } else {
        info!("On_failure command completed successfully");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_execute_shell_command_success() {
        let result = execute_shell_command("echo 'hello world'", Duration::from_secs(30)).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
    }

    #[tokio::test]
    async fn test_execute_shell_command_failure() {
        let result = execute_shell_command("false", Duration::from_secs(30)).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.status.success());
    }

    #[tokio::test]
    async fn test_shell_command_timeout() {
        let timeout = std::time::Duration::from_millis(100);
        let result = if cfg!(target_os = "windows") {
            execute_shell_command("timeout /t 1", timeout).await
        } else {
            execute_shell_command("sleep 1", timeout).await
        };

        assert!(result.is_err());
    }
}
