use anyhow::Result;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;
use tokio::sync::Mutex;

pub(crate) struct Database {
    pub(crate) writer: SqlitePool,
    pub(crate) readers: SqlitePool,
}

// Two session managers can open the same workspace. Share SQLx's FIFO permit
// queue for that file, without keeping closed workspaces alive.
static FILES: LazyLock<Mutex<HashMap<PathBuf, Weak<Database>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) async fn open(directory: &Path, storage: &str) -> Result<Arc<Database>> {
    tokio::fs::create_dir_all(directory).await?;
    let dir = tokio::fs::symlink_metadata(directory).await?;
    anyhow::ensure!(dir.is_dir(), "Invalid storage directory");
    let directory = tokio::fs::canonicalize(directory).await?;
    let path = directory.join(format!("{storage}.sqlite3"));
    let mut files = FILES.lock().await;
    if let Some(db) = files.get(&path).and_then(Weak::upgrade) {
        return Ok(db);
    }
    files.retain(|_, file| file.strong_count() > 0);
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let file = directory.join(format!("{storage}.sqlite3{suffix}"));
        match tokio::fs::symlink_metadata(file).await {
            Ok(meta) => {
                anyhow::ensure!(meta.is_file(), "Invalid database file");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    anyhow::ensure!(
                        meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() },
                        "Unsafe database file"
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full);
    let writer = SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(1)
        .connect_with(options.clone().create_if_missing(true))
        .await?;
    let readers = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_lazy_with(options.pragma("query_only", "ON"));
    let database = Arc::new(Database { writer, readers });
    files.insert(path, Arc::downgrade(&database));
    Ok(database)
}

pub(crate) async fn begin_storage_write(
    pool: &SqlitePool,
) -> Result<Transaction<'_, Sqlite>, sqlx::Error> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

pub(crate) fn numbered_parameters(sql: &str) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(sql.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wal_readers_do_not_wait_for_queued_writers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = open(dir.path(), "test").await?;
        let other = open(dir.path(), "test").await?;
        assert!(Arc::ptr_eq(&db, &other));
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&db.readers)
            .await?;
        assert_eq!(mode, "wal");
        sqlx::query("CREATE TABLE counts(n INTEGER)")
            .execute(&db.writer)
            .await?;
        sqlx::query("INSERT INTO counts VALUES (0)")
            .execute(&db.writer)
            .await?;
        assert!(sqlx::query("DELETE FROM counts")
            .execute(&db.readers)
            .await
            .is_err());
        let mut tx = begin_storage_write(&db.writer).await?;
        sqlx::query("UPDATE counts SET n = 1")
            .execute(&mut *tx)
            .await?;
        let next = other.writer.acquire();
        tokio::pin!(next);
        assert!(futures::poll!(&mut next).is_pending());
        let count = sqlx::query_scalar::<_, i64>("SELECT n FROM counts")
            .fetch_one(&db.readers)
            .await?;
        assert_eq!(count, 0);
        tx.commit().await?;
        drop(next.await?);
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..64 {
            let db = db.clone();
            tasks.spawn(async move {
                let mut tx = begin_storage_write(&db.writer).await?;
                sqlx::query("UPDATE counts SET n = n + 1")
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await
            });
        }
        while let Some(done) = tasks.join_next().await {
            done??;
        }
        drop(other);
        drop(db);
        let db = open(dir.path(), "test").await?;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT n FROM counts")
                .fetch_one(&db.readers)
                .await?,
            65
        );
        Ok(())
    }
}
