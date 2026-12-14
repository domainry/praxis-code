use crate::database::RUNTIME_SOCKET_DIRECTORY;
use anyhow::{bail, ensure, Context, Result};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::{Child, Command};

const POSTGRES_BIN_DIRECTORIES: &[&str] = &[
    "/usr/lib/postgresql/18/bin",
    "/usr/lib/postgresql/17/bin",
    "/usr/lib/postgresql/15/bin",
    "/usr/bin",
];
const DATA_DIRECTORY: &str = "/workspaces/.praxis-runtime/postgres";

pub(crate) struct RuntimePostgres(Child);

impl RuntimePostgres {
    pub(crate) async fn start() -> Result<Self> {
        crate::runtime_metadata::prepare_private_directory(Path::new(
            "/workspaces/.praxis-runtime",
        ))?;
        crate::runtime_metadata::prepare_private_directory(Path::new(RUNTIME_SOCKET_DIRECTORY))?;
        let data = Path::new(DATA_DIRECTORY);
        crate::runtime_metadata::prepare_private_directory(data)?;
        if !data.join("PG_VERSION").try_exists()? {
            let status = command("initdb")
                .args([
                    "-D",
                    DATA_DIRECTORY,
                    "--username=praxis",
                    "--auth-local=peer",
                    "--auth-host=reject",
                    "--locale=C.UTF-8",
                    "--encoding=UTF8",
                    "--no-instructions",
                ])
                .status()
                .await?;
            ensure!(status.success(), "Runtime PostgreSQL initialization failed");
        }

        let version = std::fs::symlink_metadata(data.join("PG_VERSION"))?;
        ensure!(
            version.is_file()
                && version.uid() == unsafe { libc::geteuid() }
                && version.nlink() == 1
                && version.permissions().mode() & 0o022 == 0,
            "Runtime PostgreSQL cluster version file is unsafe"
        );
        let child = command("postgres")
            .args([
                "-D",
                DATA_DIRECTORY,
                "-c",
                "listen_addresses=",
                "-c",
                "port=5432",
                "-c",
                &format!("unix_socket_directories={RUNTIME_SOCKET_DIRECTORY}"),
                "-c",
                "unix_socket_permissions=0700",
                "-c",
                "max_connections=32",
                "-c",
                "shared_buffers=16MB",
                "-c",
                "max_parallel_workers=0",
                "-c",
                "max_worker_processes=0",
                "-c",
                "dynamic_shared_memory_type=mmap",
                "-c",
                "log_parameter_max_length_on_error=0",
                "-c",
                "log_statement=none",
                "-c",
                "log_min_error_statement=panic",
            ])
            .kill_on_drop(true)
            .spawn()
            .context("Unable to start Runtime PostgreSQL")?;
        let mut postgres = Self(child);
        for _ in 0..100 {
            ensure!(
                postgres.0.try_wait()?.is_none(),
                "Runtime PostgreSQL stopped during startup"
            );
            if postgres_command("pg_isready").status().await?.success() {
                let exists = postgres_command("psql")
                    .args([
                        "-X",
                        "-d",
                        "postgres",
                        "-Atc",
                        "SELECT 1 FROM pg_catalog.pg_database WHERE datname = 'praxis'",
                    ])
                    .stdout(Stdio::piped())
                    .output()
                    .await?;
                ensure!(
                    exists.status.success(),
                    "Runtime PostgreSQL database check failed"
                );
                if exists.stdout != b"1\n" {
                    let status = postgres_command("createdb").arg("praxis").status().await?;
                    ensure!(
                        status.success(),
                        "Runtime PostgreSQL database creation failed"
                    );
                }
                return Ok(postgres);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("Runtime PostgreSQL did not become ready")
    }

    pub(crate) async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.0.wait().await
    }
}

impl RuntimePostgres {
    pub(crate) async fn shutdown(&mut self) -> Result<()> {
        let status = command("pg_ctl")
            .args(["stop", "-D", DATA_DIRECTORY, "-m", "fast", "-w", "-t", "8"])
            .status()
            .await?;
        ensure!(status.success(), "Runtime PostgreSQL shutdown failed");
        self.0.wait().await?;
        Ok(())
    }
}

fn postgres_binary_directory() -> &'static str {
    POSTGRES_BIN_DIRECTORIES
        .iter()
        .copied()
        .find(|dir| {
            Path::new(dir).join("initdb").is_file() && Path::new(dir).join("postgres").is_file()
        })
        .unwrap_or("/usr/bin")
}

fn command(binary: &str) -> Command {
    let mut command = Command::new(format!("{}/{binary}", postgres_binary_directory()));
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn postgres_command(binary: &str) -> Command {
    let mut command = command(binary);
    command.args(["-h", RUNTIME_SOCKET_DIRECTORY, "-p", "5432", "-U", "praxis"]);
    command
}
