use rmcp::transport::TokioChildProcess;
use std::ffi::OsStr;
use std::io;
#[cfg(target_os = "linux")]
use std::sync::{mpsc, OnceLock};
use tokio::process::ChildStderr;
use tokio::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW_FLAG: u32 = 0x08000000;

#[cfg(target_os = "linux")]
fn configure_parent_death_signal(command: &mut Command) {
    let parent_pid = unsafe { libc::getpid() };

    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }

            if libc::getppid() != parent_pid {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }

            Ok(())
        });
    }
}

pub trait SubprocessExt {
    fn set_no_window(&mut self) -> &mut Self;
    fn scrub_inherited_sensitive_environment(&mut self) -> &mut Self;
}

pub fn is_sensitive_environment_key(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    matches!(
        key.as_str(),
        "AUTHORIZATION"
            | "AWS_ACCESS_KEY_ID"
            | "AWS_CONTAINER_AUTHORIZATION_TOKEN"
            | "AWS_CONTAINER_CREDENTIALS_FULL_URI"
            | "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"
            | "AWS_SECRET_ACCESS_KEY"
            | "AWS_SESSION_TOKEN"
            | "AWS_WEB_IDENTITY_TOKEN_FILE"
            | "AZURE_CLIENT_SECRET"
            | "AZURE_FEDERATED_TOKEN_FILE"
            | "GOOGLE_APPLICATION_CREDENTIALS"
            | "GOOSE_SERVER__SECRET_KEY"
            | "KUBECONFIG"
            | "MSI_SECRET"
    ) || key.ends_with("_API_KEY")
        || key.ends_with("_ACCESS_KEY")
        || key.ends_with("_AUTH_TOKEN")
        || key.ends_with("_CLIENT_SECRET")
        || key.ends_with("_CREDENTIAL")
        || key.ends_with("_CREDENTIALS")
        || key.ends_with("_DATABASE_URL")
        || key.ends_with("_DSN")
        || key.ends_with("_PASSWORD")
        || key.ends_with("_PRIVATE_KEY")
        || key.ends_with("_SECRET")
        || key.ends_with("_SECRET_KEY")
        || key.ends_with("_TOKEN")
        || (key.starts_with("OTEL_EXPORTER_OTLP")
            && (key.ends_with("_HEADERS")
                || key.ends_with("_CLIENT_KEY")
                || key.ends_with("_CLIENT_CERTIFICATE")))
}

fn scrub_tokio_command_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if is_sensitive_environment_key(&key) {
            command.env_remove(key);
        }
    }
}

fn scrub_std_command_environment(command: &mut std::process::Command) {
    for (key, _) in std::env::vars_os() {
        if is_sensitive_environment_key(&key) {
            command.env_remove(key);
        }
    }
}

/// Creates a Git command that rejects implicit bare repositories and cannot run a
/// repository-configured fsmonitor hook.
pub fn git_command() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.scrub_inherited_sensitive_environment().args([
        "-c",
        "safe.bareRepository=explicit",
        "-c",
        "core.fsmonitor=false",
    ]);
    command
}

impl SubprocessExt for Command {
    fn set_no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            self.creation_flags(CREATE_NO_WINDOW_FLAG);
        }
        self
    }

    fn scrub_inherited_sensitive_environment(&mut self) -> &mut Self {
        scrub_tokio_command_environment(self);
        self
    }
}

impl SubprocessExt for std::process::Command {
    fn set_no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(CREATE_NO_WINDOW_FLAG);
        }
        self
    }

    fn scrub_inherited_sensitive_environment(&mut self) -> &mut Self {
        scrub_std_command_environment(self);
        self
    }
}

fn configure_common_subprocess(command: &mut Command) {
    // Isolate subprocess into its own process group so it does not receive
    // SIGINT when the user presses Ctrl+C in the terminal.
    #[cfg(unix)]
    command.process_group(0);
    command.set_no_window();
}

#[allow(unused_variables)]
pub fn configure_subprocess(command: &mut Command) {
    configure_common_subprocess(command);
    #[cfg(target_os = "linux")]
    configure_parent_death_signal(command);
}

#[cfg(target_os = "linux")]
struct LongLivedSpawnRequest {
    command: Command,
    runtime: tokio::runtime::Handle,
    response: tokio::sync::oneshot::Sender<io::Result<(TokioChildProcess, Option<ChildStderr>)>>,
}

#[cfg(target_os = "linux")]
fn long_lived_spawn_sender() -> io::Result<mpsc::Sender<LongLivedSpawnRequest>> {
    static SENDER: OnceLock<io::Result<mpsc::Sender<LongLivedSpawnRequest>>> = OnceLock::new();

    match SENDER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<LongLivedSpawnRequest>();
        std::thread::Builder::new()
            .name("goose-extension-spawner".to_owned())
            .spawn(move || {
                while let Ok(mut request) = receiver.recv() {
                    let _runtime_guard = request.runtime.enter();
                    configure_subprocess(&mut request.command);
                    let result = TokioChildProcess::builder(request.command)
                        .stderr(std::process::Stdio::piped())
                        .spawn();
                    let _ = request.response.send(result);
                }
            })
            .map(|_| sender)
    }) {
        Ok(sender) => Ok(sender.clone()),
        Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
    }
}

/// Spawn a long-lived MCP subprocess without tying Linux parent-death cleanup
/// to the Tokio worker that happened to request it.
pub async fn spawn_long_lived_mcp_subprocess(
    command: Command,
) -> io::Result<(TokioChildProcess, Option<ChildStderr>)> {
    #[cfg(target_os = "linux")]
    {
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        long_lived_spawn_sender()?
            .send(LongLivedSpawnRequest {
                command,
                runtime,
                response: response_tx,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "extension spawner exited"))?;
        response_rx
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "extension spawner exited"))?
    }

    #[cfg(not(target_os = "linux"))]
    {
        let mut command = command;
        configure_subprocess(&mut command);
        TokioChildProcess::builder(command)
            .stderr(std::process::Stdio::piped())
            .spawn()
    }
}

#[cfg(test)]
mod tests {
    use super::is_sensitive_environment_key;
    use std::ffi::OsStr;

    #[test]
    fn credential_environment_keys_are_classified_without_matching_normal_build_state() {
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "GOOSE_SERVER__SECRET_KEY",
            "DATABASE_DSN",
            "OTEL_EXPORTER_OTLP_HEADERS",
        ] {
            assert!(is_sensitive_environment_key(OsStr::new(key)), "{key}");
        }

        for key in [
            "PATH",
            "HOME",
            "LANG",
            "CARGO_HOME",
            "GOPATH",
            "GOOSE_MAX_TOKENS",
            "NODE_ENV",
        ] {
            assert!(!is_sensitive_environment_key(OsStr::new(key)), "{key}");
        }
    }
}
