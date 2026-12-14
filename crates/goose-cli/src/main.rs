#![recursion_limit = "256"]

use anyhow::Result;
use goose_cli::cli::cli;
#[cfg(unix)]
use std::io::Write;

/// Enable ANSI/VT escape sequence processing on Windows Console Host.
///
/// Without this, spinners and progress bars from cliclack/indicatif render as
/// repeated new lines instead of updating in place, because Windows Console Host
/// does not process ANSI escapes by default.
#[cfg(windows)]
fn enable_windows_vt_processing() {
    // colors_supported() has the side effect of calling SetConsoleMode with
    // ENABLE_VIRTUAL_TERMINAL_PROCESSING on the underlying console handle.
    let _ = console::Term::stdout().features().colors_supported();
    let _ = console::Term::stderr().features().colors_supported();
}

fn install_managed_runtime_panic_hook() {
    std::panic::set_hook(Box::new(|_| {
        eprintln!("Praxis Runtime terminated unexpectedly");
    }));
}

async fn run() -> Result<()> {
    let managed_runtime = goose_cli::logging::is_managed_runtime_invocation(std::env::args_os());
    #[cfg(feature = "praxis-runtime")]
    if managed_runtime {
        goose::runtime::install_managed_runtime_process_boundary()?;
    }
    let request_logs_enabled =
        goose_cli::logging::request_logs_enabled_for_invocation(std::env::args_os());
    if let Err(e) = goose_cli::logging::setup_logging(None, request_logs_enabled, managed_runtime) {
        if managed_runtime {
            eprintln!("Praxis Runtime observability initialization failed");
        } else {
            eprintln!("Warning: Failed to initialize logging: {e}");
        }
    }

    #[cfg(feature = "online-model-meta")]
    goose::model_catalog::initialize();

    let result = cli().await;

    #[cfg(feature = "otel")]
    if goose::otel::otlp::is_otlp_initialized() {
        goose::otel::otlp::shutdown_otlp();
    }

    result
}

fn main() -> Result<()> {
    let managed_runtime = goose_cli::logging::is_managed_runtime_invocation(std::env::args_os());
    if managed_runtime {
        install_managed_runtime_panic_hook();
    }
    #[cfg(unix)]
    if std::env::args_os()
        .next()
        .and_then(|value| {
            std::path::PathBuf::from(value)
                .file_name()
                .map(|name| name.to_owned())
        })
        .is_some_and(|name| name == "xdg-open")
    {
        let authorization_url = std::env::args()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("Codex browser login URL is required"))?;
        let codex_home = std::env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("Codex browser bridge requires CODEX_HOME"))?;
        let mut stream = std::os::unix::net::UnixStream::connect(
            goose::acp::runtime_browser_open_socket_path(&codex_home),
        )?;
        stream.write_all(authorization_url.as_bytes())?;
        return Ok(());
    }

    #[cfg(windows)]
    enable_windows_vt_processing();

    let handle = std::thread::Builder::new()
        .name("goose-cli-main".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("Failed to build Tokio runtime");
            runtime.block_on(run())
        })
        .map_err(|e| anyhow::anyhow!("Failed to spawn goose-cli main thread: {}", e))?;

    let result = handle
        .join()
        .map_err(|_| anyhow::anyhow!("goose-cli main thread panicked"))?;
    if managed_runtime && result.is_err() {
        return Err(anyhow::anyhow!("Praxis Runtime failed"));
    }
    result
}
