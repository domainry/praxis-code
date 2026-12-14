use anyhow::Result;
use goose::providers::utils::init_goose_request_log;
use std::ffi::OsStr;
use std::sync::OnceLock;

// Used to ensure we only set up tracing once
static INIT: OnceLock<Result<()>> = OnceLock::new();

/// Sets up the logging infrastructure for the CLI.
/// Logs go to a JSON file only (no console output).
pub fn setup_logging(
    name: Option<&str>,
    enable_request_log: bool,
    managed_runtime: bool,
) -> &'static Result<()> {
    INIT.get_or_init(|| {
        use tracing_subscriber::util::SubscriberInitExt;

        if enable_request_log {
            init_goose_request_log()?;
        }
        let config = goose::logging::LoggingConfig {
            component: "cli",
            name,
            extra_directives: &["goose_cli=info"],
            console: false,
            json: true,
            managed_runtime,
        };
        let subscriber = goose::logging::build_logging_subscriber(&config)?;

        subscriber
            .try_init()
            .map_err(|e| anyhow::anyhow!("Failed to set global subscriber: {}", e))?;
        Ok(())
    })
}

pub fn request_logs_enabled_for_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if !cfg!(unix) {
        return false;
    }
    let mut args = args.into_iter();
    let _binary = args.next();
    !args
        .next()
        .is_some_and(|command| command.as_ref() == OsStr::new("runtime"))
}

pub fn is_managed_runtime_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut args = args.into_iter();
    let _binary = args.next();
    args.next()
        .is_some_and(|command| command.as_ref() == OsStr::new("runtime"))
}

#[cfg(test)]
mod tests {
    use super::{is_managed_runtime_invocation, request_logs_enabled_for_invocation};
    use std::env;
    use std::ffi::OsString;
    use tempfile::TempDir;

    fn setup_temp_home() -> TempDir {
        let temp_dir = TempDir::new().unwrap();
        if cfg!(windows) {
            env::set_var("USERPROFILE", temp_dir.path());
        } else {
            env::set_var("HOME", temp_dir.path());
        }
        temp_dir
    }

    #[test]
    fn praxis_runtime_does_not_enable_full_llm_request_logs() {
        assert!(!request_logs_enabled_for_invocation([
            OsString::from("goose"),
            OsString::from("runtime"),
        ]));
        assert_eq!(
            request_logs_enabled_for_invocation([OsString::from("goose"), OsString::from("acp"),]),
            cfg!(unix)
        );
        assert!(is_managed_runtime_invocation([
            OsString::from("goose"),
            OsString::from("runtime"),
        ]));
        assert!(!is_managed_runtime_invocation([
            OsString::from("goose"),
            OsString::from("acp"),
        ]));
    }

    #[test]
    fn test_log_directory_creation() {
        let _temp_dir = setup_temp_home();
        let log_dir = goose::logging::prepare_log_directory("cli", true).unwrap();
        assert!(log_dir.exists());
        assert!(log_dir.is_dir());

        let path_components: Vec<_> = log_dir.components().collect();
        assert!(path_components
            .iter()
            .any(|c| c.as_os_str() == "praxis-code"));
        assert!(path_components.iter().any(|c| c.as_os_str() == "logs"));
        assert!(path_components.iter().any(|c| c.as_os_str() == "cli"));
    }

    #[tokio::test]
    async fn test_default_filter_avoids_debug_by_default() {
        // The shared helper honours RUST_LOG; without it the defaults apply.
        // We just smoke-check that building the subscriber doesn't panic.
        let _temp_dir = setup_temp_home();
        let config = goose::logging::LoggingConfig {
            component: "cli-test",
            name: None,
            extra_directives: &["goose_cli=info"],
            console: false,
            json: true,
            managed_runtime: false,
        };
        assert!(goose::logging::build_logging_subscriber(&config).is_ok());
    }
}
