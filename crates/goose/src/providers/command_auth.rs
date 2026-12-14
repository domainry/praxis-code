use anyhow::Result;
use async_trait::async_trait;
use oi_kit_providers::declarative::AuthConfig;
use reqwest::header;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::RwLock;

use super::api_client::AuthProvider;
use crate::config::Config;
use crate::subprocess::{configure_subprocess, SubprocessExt};

const DEFAULT_AUTH_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_COMMAND_STDOUT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_AUTH_TOKEN_BYTES: usize = 16 * 1024;

struct CachedCredential {
    token: String,
    fetched_at: Instant,
}

/// Fetches a credential by running a user-configured command and caches the
/// result for `refresh_interval` before re-running it. Runtime counterpart of
/// `DeclarativeProviderConfig::auth`, for custom providers whose credentials
/// are short-lived and issued by an external script rather than a static key.
pub struct CommandAuthProvider {
    command: String,
    args: Vec<String>,
    refresh_interval: Duration,
    timeout: Duration,
    /// Working directory for the command, and the base a relative `command`
    /// resolves against. Captured once at construction (defaults to goose's
    /// current directory at that point), not re-read per invocation.
    cwd: PathBuf,
    header_name: String,
    header_value_prefix: String,
    cached: Arc<RwLock<Option<CachedCredential>>>,
}

impl CommandAuthProvider {
    pub fn new(
        auth_config: &AuthConfig,
        header_name: impl Into<String>,
        header_value_prefix: impl Into<String>,
    ) -> Result<Self> {
        auth_config.validate()?;
        anyhow::ensure!(
            !Config::global().has_runtime_overrides(),
            "Provider auth commands are disabled in managed Runtime"
        );
        // Made absolute up front: `cwd` doubles as both `current_dir` for the
        // spawned process and the join base in `resolve_program`, and a
        // relative value would otherwise be applied twice (once by us, once
        // by the OS resolving a relative program path against the process's
        // now-`current_dir`-ed working directory).
        let cwd = auth_config
            .cwd
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = if cwd.is_absolute() {
            cwd
        } else {
            std::env::current_dir()
                .map_err(|_| anyhow::anyhow!("Provider auth working directory is unavailable"))?
                .join(cwd)
        };
        let header_name = header_name.into();
        let header_value_prefix = header_value_prefix.into();
        header::HeaderName::from_bytes(header_name.as_bytes())
            .map_err(|_| anyhow::anyhow!("Provider auth header name is invalid"))?;
        header::HeaderValue::from_str(&header_value_prefix)
            .map_err(|_| anyhow::anyhow!("Provider auth header prefix is invalid"))?;
        Ok(Self {
            command: auth_config.command.clone(),
            args: auth_config.args.clone(),
            refresh_interval: Duration::from_secs(auth_config.refresh_interval),
            timeout: auth_config
                .timeout_seconds
                .map(Duration::from_secs)
                .unwrap_or(DEFAULT_AUTH_COMMAND_TIMEOUT),
            cwd,
            header_name,
            header_value_prefix,
            cached: Arc::new(RwLock::new(None)),
        })
    }

    async fn fetch_token(&self) -> Result<String> {
        let program = resolve_program(&self.command, &self.cwd);
        let mut command = tokio::process::Command::new(&program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            // No stdin, so a script that unexpectedly tries to prompt fails
            // fast instead of hanging on the parent's stdin. `kill_on_drop`
            // is a fallback for exit paths other than the timeout below,
            // which kills the whole process group explicitly — the direct
            // child alone wouldn't take a shell pipeline's descendants with
            // it, since `configure_subprocess` puts the child in its own
            // new process group.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .scrub_inherited_sensitive_environment();
        configure_subprocess(&mut command);

        let mut child = command
            .spawn()
            .map_err(|_| anyhow::anyhow!("Provider auth command could not be started"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Provider auth command output is unavailable"))?;
        let mut stdout_task = tokio::spawn(read_auth_command_stdout(stdout));
        let pid = child.id();
        let status = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(Ok(status)) => status,
            Ok(Err(_)) => {
                terminate_auth_command_process_group(pid);
                let _ = child.kill().await;
                stdout_task.abort();
                anyhow::bail!("Provider auth command failed");
            }
            Err(_) => {
                terminate_auth_command_process_group(pid);
                let _ = child.kill().await;
                stdout_task.abort();
                anyhow::bail!("Provider auth command timed out");
            }
        };
        let stdout = match tokio::time::timeout(AUTH_COMMAND_STDOUT_TIMEOUT, &mut stdout_task).await
        {
            Ok(Ok(result)) => result?,
            Ok(Err(_)) => {
                terminate_auth_command_process_group(pid);
                anyhow::bail!("Provider auth command output task failed");
            }
            Err(_) => {
                terminate_auth_command_process_group(pid);
                stdout_task.abort();
                anyhow::bail!("Provider auth command output timed out");
            }
        };
        anyhow::ensure!(status.success(), "Provider auth command failed");
        parse_auth_command_token(stdout, &self.header_value_prefix)
    }

    /// `refresh_interval: 0` means "never expire proactively" — matching
    /// Codex's `refresh_interval_ms: 0` convention — so the credential is
    /// only refreshed reactively, via `refresh_credentials()` after an auth
    /// failure, not on a TTL.
    fn is_fresh(&self, cached: &CachedCredential) -> bool {
        self.refresh_interval.is_zero() || cached.fetched_at.elapsed() < self.refresh_interval
    }
}

async fn read_auth_command_stdout(stdout: tokio::process::ChildStdout) -> Result<Vec<u8>> {
    let mut stdout = stdout.take((MAX_AUTH_TOKEN_BYTES + 1) as u64);
    let mut bytes = Vec::new();
    stdout
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| anyhow::anyhow!("Provider auth command output could not be read"))?;
    anyhow::ensure!(
        bytes.len() <= MAX_AUTH_TOKEN_BYTES,
        "Provider auth command returned too much data"
    );
    Ok(bytes)
}

fn parse_auth_command_token(bytes: Vec<u8>, header_value_prefix: &str) -> Result<String> {
    let output = String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("Provider auth command returned invalid data"))?;
    let token = output
        .strip_suffix("\r\n")
        .or_else(|| output.strip_suffix('\n'))
        .unwrap_or(&output);
    anyhow::ensure!(
        !token.is_empty() && token.trim() == token,
        "Provider auth command returned invalid data"
    );
    header::HeaderValue::from_str(&format!("{header_value_prefix}{token}"))
        .map_err(|_| anyhow::anyhow!("Provider auth command returned invalid data"))?;
    Ok(token.to_string())
}

#[cfg(unix)]
fn terminate_auth_command_process_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn terminate_auth_command_process_group(_pid: Option<u32>) {}

/// A bare command name (no path separator) is left alone for `PATH` lookup;
/// an absolute path is used as-is; a relative path is resolved against `cwd`.
fn resolve_program(command: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(command);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    if path.components().count() > 1 {
        return cwd.join(path);
    }
    PathBuf::from(command)
}

#[async_trait]
impl AuthProvider for CommandAuthProvider {
    async fn get_auth_header(&self) -> Result<(String, String)> {
        // Try read lock first for better concurrency
        if let Some(cached) = self.cached.read().await.as_ref() {
            if self.is_fresh(cached) {
                return Ok((
                    self.header_name.clone(),
                    format!("{}{}", self.header_value_prefix, cached.token),
                ));
            }
        }

        // Take write lock only if needed
        let mut guard = self.cached.write().await;

        // Double-check freshness after acquiring write lock
        if let Some(cached) = guard.as_ref() {
            if self.is_fresh(cached) {
                return Ok((
                    self.header_name.clone(),
                    format!("{}{}", self.header_value_prefix, cached.token),
                ));
            }
        }

        // Get a new token. No fallback to a stale cached token on failure:
        // that would surface as a confusing downstream 401 instead of a
        // clear "the refresh command failed" error.
        let token = self.fetch_token().await?;
        *guard = Some(CachedCredential {
            token: token.clone(),
            fetched_at: Instant::now(),
        });

        Ok((
            self.header_name.clone(),
            format!("{}{}", self.header_value_prefix, token),
        ))
    }

    async fn refresh_credentials(&self) -> Result<()> {
        *self.cached.write().await = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth_config(
        command: impl Into<String>,
        args: Vec<impl Into<String>>,
        refresh_interval: u64,
    ) -> AuthConfig {
        AuthConfig {
            command: command.into(),
            args: args.into_iter().map(Into::into).collect(),
            refresh_interval,
            timeout_seconds: None,
            cwd: None,
        }
    }

    /// A command whose stdout differs on every invocation (this process's own
    /// PID / a fresh pseudo-random draw), so two captured values back-to-back
    /// prove whether the underlying command was actually re-run.
    #[cfg(unix)]
    fn distinct_value_command() -> (&'static str, Vec<&'static str>) {
        ("sh", vec!["-c", "echo $$"])
    }
    #[cfg(windows)]
    fn distinct_value_command() -> (&'static str, Vec<&'static str>) {
        ("cmd", vec!["/C", "echo %RANDOM%%RANDOM%%RANDOM%"])
    }

    #[cfg(unix)]
    fn sleep_seconds_command(seconds: u64) -> (&'static str, Vec<String>) {
        ("sleep", vec![seconds.to_string()])
    }
    #[cfg(windows)]
    fn sleep_seconds_command(seconds: u64) -> (&'static str, Vec<String>) {
        (
            "powershell",
            vec![
                "-NoProfile".to_string(),
                "-Command".to_string(),
                format!("Start-Sleep -Seconds {seconds}"),
            ],
        )
    }

    #[cfg(unix)]
    fn fail_command() -> (&'static str, Vec<&'static str>) {
        ("sh", vec!["-c", "exit 1"])
    }
    #[cfg(windows)]
    fn fail_command() -> (&'static str, Vec<&'static str>) {
        ("cmd", vec!["/C", "exit 1"])
    }

    #[cfg(unix)]
    fn fail_after_printing_command(text: &str) -> (&'static str, Vec<String>) {
        ("sh", vec!["-c".to_string(), format!("echo {text}; exit 1")])
    }
    #[cfg(windows)]
    fn fail_after_printing_command(text: &str) -> (&'static str, Vec<String>) {
        (
            "cmd",
            vec!["/C".to_string(), format!("echo {text} & exit 1")],
        )
    }

    #[cfg(unix)]
    fn fail_after_stderr_command(text: &str) -> (&'static str, Vec<String>) {
        (
            "sh",
            vec!["-c".to_string(), format!("echo {text} >&2; exit 1")],
        )
    }
    #[cfg(windows)]
    fn fail_after_stderr_command(text: &str) -> (&'static str, Vec<String>) {
        (
            "cmd",
            vec!["/C".to_string(), format!("echo {text} 1>&2 & exit 1")],
        )
    }

    #[tokio::test]
    async fn caches_token_within_refresh_interval() {
        // A fresh value on every invocation, so two equal results back-to-back
        // prove the command was only run once.
        let (command, args) = distinct_value_command();
        let provider = CommandAuthProvider::new(
            &auth_config(command, args, 3600),
            "Authorization",
            "Bearer ",
        )
        .unwrap();

        let (header, first) = provider.get_auth_header().await.unwrap();
        assert_eq!(header, "Authorization");
        let (_, second) = provider.get_auth_header().await.unwrap();

        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn refetches_after_ttl_expires() {
        let (command, args) = distinct_value_command();
        let provider =
            CommandAuthProvider::new(&auth_config(command, args, 1), "Authorization", "Bearer ")
                .unwrap();

        let (_, first) = provider.get_auth_header().await.unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let (_, second) = provider.get_auth_header().await.unwrap();

        assert_ne!(first, second);
    }

    #[tokio::test]
    async fn zero_refresh_interval_disables_proactive_refresh() {
        // Matches Codex's `refresh_interval_ms: 0` convention: the cache
        // never ages out on its own, only `refresh_credentials()` (the
        // reactive, on-401 path) invalidates it.
        let (command, args) = distinct_value_command();
        let provider =
            CommandAuthProvider::new(&auth_config(command, args, 0), "Authorization", "Bearer ")
                .unwrap();

        let (_, first) = provider.get_auth_header().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_, second) = provider.get_auth_header().await.unwrap();
        assert_eq!(first, second);

        provider.refresh_credentials().await.unwrap();
        let (_, third) = provider.get_auth_header().await.unwrap();
        assert_ne!(second, third);
    }

    #[tokio::test]
    async fn refresh_credentials_forces_refetch() {
        let (command, args) = distinct_value_command();
        let provider = CommandAuthProvider::new(
            &auth_config(command, args, 3600),
            "Authorization",
            "Bearer ",
        )
        .unwrap();

        let (_, first) = provider.get_auth_header().await.unwrap();
        provider.refresh_credentials().await.unwrap();
        let (_, second) = provider.get_auth_header().await.unwrap();

        assert_ne!(first, second);
    }

    #[tokio::test]
    async fn enforces_timeout() {
        let (command, args) = sleep_seconds_command(5);
        let mut config = auth_config(command, args, 3600);
        config.timeout_seconds = Some(1);
        let provider = CommandAuthProvider::new(&config, "Authorization", "Bearer ").unwrap();

        let start = Instant::now();
        let result = provider.get_auth_header().await;
        assert!(result.is_err());
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn errors_on_nonzero_exit_without_falling_back_to_stale_cache() {
        let (command, args) = fail_command();
        let provider = CommandAuthProvider::new(
            &auth_config(command, args, 3600),
            "Authorization",
            "Bearer ",
        )
        .unwrap();
        // Seed a valid cached credential, then invalidate it the same way a
        // 401 response does, so the next fetch attempt hits the failing
        // command instead of returning the still-fresh cached value.
        *provider.cached.write().await = Some(CachedCredential {
            token: "stale-token".to_string(),
            fetched_at: Instant::now(),
        });
        provider.refresh_credentials().await.unwrap();

        let result = provider.get_auth_header().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn error_message_does_not_leak_stdout() {
        let (command, args) = fail_after_printing_command("super-secret-token");
        let provider = CommandAuthProvider::new(
            &auth_config(command, args, 3600),
            "Authorization",
            "Bearer ",
        )
        .unwrap();

        let err = provider.get_auth_header().await.unwrap_err();
        assert!(!err.to_string().contains("super-secret-token"));
    }

    #[tokio::test]
    async fn error_message_does_not_leak_stderr_or_command_path() {
        let (command, args) = fail_after_stderr_command("super-secret-token");
        let mut config = auth_config(command, args, 3600);
        config.cwd = Some(
            std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
        let provider = CommandAuthProvider::new(&config, "Authorization", "Bearer ").unwrap();

        let error = provider.get_auth_header().await.unwrap_err().to_string();
        assert!(!error.contains("super-secret-token"));
        assert!(!error.contains(&config.cwd.unwrap()));
    }

    #[test]
    fn token_output_requires_one_safe_bounded_header_value() {
        assert_eq!(
            parse_auth_command_token(b"token\n".to_vec(), "Bearer ").unwrap(),
            "token"
        );
        assert_eq!(
            parse_auth_command_token(b"token\r\n".to_vec(), "Bearer ").unwrap(),
            "token"
        );
        for output in [
            b"".as_slice(),
            b" token\n".as_slice(),
            b"token\nsecond\n".as_slice(),
            b"token\nInjected: value".as_slice(),
            &[0xff, 0xfe],
        ] {
            assert!(parse_auth_command_token(output.to_vec(), "Bearer ").is_err());
        }
    }

    #[test]
    fn resolve_program_leaves_bare_names_for_path_lookup() {
        let resolved = resolve_program("aws", Path::new("/some/cwd"));
        assert_eq!(resolved, PathBuf::from("aws"));
    }

    #[test]
    fn resolve_program_leaves_absolute_paths_unchanged() {
        let resolved = resolve_program("/usr/local/bin/get-token.sh", Path::new("/some/cwd"));
        assert_eq!(resolved, PathBuf::from("/usr/local/bin/get-token.sh"));
    }

    #[test]
    fn resolve_program_joins_relative_paths_against_cwd() {
        let resolved = resolve_program("./scripts/get-token.sh", Path::new("/some/cwd"));
        assert_eq!(
            resolved,
            Path::new("/some/cwd").join("./scripts/get-token.sh")
        );
    }

    #[test]
    fn relative_cwd_is_resolved_to_absolute_before_use() {
        // A relative `cwd` must become absolute once, at construction, so it
        // isn't applied twice: once by `resolve_program`'s join, once by the
        // OS resolving a relative program path against the already
        // `current_dir`-ed child process.
        let mut config = auth_config("./get-token", Vec::<&str>::new(), 3600);
        config.cwd = Some("some/relative/dir".to_string());
        let provider = CommandAuthProvider::new(&config, "Authorization", "Bearer ").unwrap();

        assert!(provider.cwd.is_absolute());
        assert_eq!(
            provider.cwd,
            std::env::current_dir().unwrap().join("some/relative/dir")
        );
    }
}
