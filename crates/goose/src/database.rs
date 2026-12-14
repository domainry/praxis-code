use anyhow::{anyhow, ensure, Result};
use sha2::{Digest, Sha256};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::{ConnectOptions, PgPool, Postgres, Transaction};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zeroize::Zeroizing;

pub(crate) const RUNTIME_SOCKET_DIRECTORY: &str = "/tmp/praxis-postgres";
pub(crate) const CLI_DATABASE_DSN_FILE: &str = "PRAXIS_CODE_POSTGRES_DSN_FILE";

pub(crate) async fn open(directory: &Path, storage: &str, managed: bool) -> Result<PgPool> {
    let options = if managed {
        PgConnectOptions::new_without_pgpass()
            .socket(RUNTIME_SOCKET_DIRECTORY)
            .database("praxis")
            .username("praxis")
            .password("")
            .port(5432)
            .ssl_mode(PgSslMode::Disable)
    } else {
        let path = std::env::var_os(CLI_DATABASE_DSN_FILE)
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow!("Set {CLI_DATABASE_DSN_FILE} to a private PostgreSQL DSN file")
            })?;
        let value = read_dsn(&path)?;
        let url = url::Url::parse(value.trim()).map_err(|_| anyhow!("Invalid PostgreSQL DSN"))?;
        ensure!(
            matches!(url.scheme(), "postgres" | "postgresql")
                && !url.username().is_empty()
                && url.password().is_some_and(|value| !value.is_empty())
                && url.host_str().is_some()
                && url.path().len() > 1
                && url.fragment().is_none(),
            "PostgreSQL DSN requires an explicit dedicated role, host and database"
        );
        ensure!(
            url.query_pairs().all(|(key, _)| matches!(
                key.as_ref(),
                "sslmode" | "sslrootcert" | "application_name"
            )),
            "PostgreSQL DSN contains unsupported options"
        );
        let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        let local_plaintext = local
            && url
                .query_pairs()
                .any(|(key, value)| key == "sslmode" && value == "disable");
        value
            .trim()
            .parse::<PgConnectOptions>()
            .map_err(|_| anyhow!("Invalid PostgreSQL DSN"))?
            .ssl_mode(if local_plaintext {
                PgSslMode::Disable
            } else {
                PgSslMode::VerifyFull
            })
    };
    let schema = storage_schema(directory, storage);
    let options = options
        .options([("search_path", schema.as_str()), ("timezone", "UTC")])
        .disable_statement_logging();
    let pool = PgPoolOptions::new()
        .max_connections(if managed { 2 } else { 4 })
        .idle_timeout(Some(Duration::from_secs(20)))
        .acquire_timeout(Duration::from_secs(8))
        .connect_with(options)
        .await
        .map_err(|_| anyhow!("Praxis PostgreSQL is unavailable"))?;
    let mut transaction = begin_storage_write(&pool).await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA IF NOT EXISTS {schema}"
    )))
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(pool)
}

pub(crate) fn storage_schema(directory: &Path, storage: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"praxis-code-postgres-storage-v1\0");
    digest.update(storage.as_bytes());
    digest.update(b"\0");
    digest.update(directory.as_os_str().as_encoded_bytes());
    use std::fmt::Write;
    let mut schema = String::with_capacity(55);
    schema.push_str("praxis_");
    for byte in &digest.finalize()[..24] {
        write!(&mut schema, "{byte:02x}").expect("writing to String is infallible");
    }
    schema
}

pub(crate) async fn begin_storage_write(
    pool: &PgPool,
) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended(current_setting('search_path'), 4644828245))")
        .execute(&mut *transaction)
        .await?;
    Ok(transaction)
}

// Only callers that construct SQL from fixed clauses or parameter counts use this helper.
pub(crate) fn numbered_parameters(sql: &str) -> sqlx::AssertSqlSafe<String> {
    let mut result = String::with_capacity(sql.len() + 16);
    for (index, clause) in sql.split('?').enumerate() {
        if index != 0 {
            result.push('$');
            result.push_str(&index.to_string());
        }
        result.push_str(clause);
    }
    sqlx::AssertSqlSafe(result)
}

fn read_dsn(path: &Path) -> Result<Zeroizing<String>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| anyhow!("Unable to open PostgreSQL DSN file"))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "The PostgreSQL DSN must be a private regular file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            metadata.nlink() == 1
                && metadata.mode() & 0o077 == 0
                && metadata.uid() == unsafe { libc::geteuid() },
            "The PostgreSQL DSN file must be owner-private"
        );
    }
    let mut content = Zeroizing::new(String::new());
    file.take(4097).read_to_string(&mut content)?;
    ensure!(content.len() <= 4096, "The PostgreSQL DSN is too long");
    Ok(content)
}
