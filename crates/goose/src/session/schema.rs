use anyhow::Result;
use sqlx::{Pool, Sqlite};

pub(super) async fn create(pool: &Pool<Sqlite>) -> Result<()> {
    let mut tx = crate::database::begin_storage_write(pool).await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS workspace_projects (
        workspace_id TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, roots TEXT NOT NULL CHECK(json_valid(roots) AND json_array_length(roots) > 0),
        pinned BOOLEAN NOT NULL, deleted BOOLEAN NOT NULL DEFAULT FALSE, position INTEGER NOT NULL,
        created_at BIGINT NOT NULL, updated_at BIGINT NOT NULL, PRIMARY KEY(workspace_id,id)
    )",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query("CREATE UNIQUE INDEX IF NOT EXISTS project_primary_root ON workspace_projects(workspace_id, json_extract(roots, '$[0]')) WHERE NOT deleted").execute(&mut *tx).await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL DEFAULT '',
            user_set_name BOOLEAN DEFAULT FALSE,
            session_type TEXT NOT NULL DEFAULT 'user',
            working_dir TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            extension_data TEXT DEFAULT '{}',
            total_tokens BIGINT,
            input_tokens BIGINT,
            output_tokens BIGINT,
            cache_read_tokens BIGINT,
            cache_write_tokens BIGINT,
            accumulated_total_tokens BIGINT,
            accumulated_input_tokens BIGINT,
            accumulated_output_tokens BIGINT,
            accumulated_cache_read_tokens BIGINT,
            accumulated_cache_write_tokens BIGINT,
            accumulated_cost REAL,
            schedule_id TEXT,
            recipe_json TEXT,
            user_recipe_values_json TEXT,
            provider_name TEXT,
            model_config_json TEXT,
            goose_mode TEXT NOT NULL DEFAULT 'auto',
            archived_at DATETIME,
            project_id TEXT,
            parent_session_id TEXT,
            system_prompt_override TEXT,
            system_prompt_extras_json TEXT
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS external_agent_sessions (
            session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            provider_name TEXT NOT NULL,
            provider_session_id TEXT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(provider_name, provider_session_id)
        )
        "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            message_id TEXT,
            session_id TEXT NOT NULL REFERENCES sessions(id),
            role TEXT NOT NULL,
            content_json TEXT NOT NULL,
            created_timestamp BIGINT NOT NULL,
            timestamp DATETIME DEFAULT CURRENT_TIMESTAMP,
            tokens BIGINT,
            metadata_json TEXT
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS usage_ledger (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            created_timestamp BIGINT NOT NULL,
            model TEXT,
            input_tokens BIGINT,
            output_tokens BIGINT,
            total_tokens BIGINT,
            cache_read_tokens BIGINT,
            cache_write_tokens BIGINT,
            cost REAL,
            cost_source TEXT,
            is_compaction BIGINT DEFAULT 0
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS runs (
            run_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            status TEXT NOT NULL CHECK (
                status IN ('queued', 'running', 'awaiting_input', 'completed', 'failed', 'cancelled')
            ),
            created_at BIGINT NOT NULL,
            started_at BIGINT,
            finished_at BIGINT,
            error_json TEXT,
            updated_at BIGINT NOT NULL
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE UNIQUE INDEX IF NOT EXISTS idx_runs_one_active_per_session
        ON runs(session_id)
        WHERE status IN ('queued', 'running', 'awaiting_input')
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS message_commands (
            message_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
            use_kind TEXT NOT NULL CHECK (use_kind IN ('prompt', 'steer')),
            content_digest TEXT NOT NULL,
            committed_at BIGINT NOT NULL
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS run_stop_commands (
            command_id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL UNIQUE REFERENCES runs(run_id) ON DELETE CASCADE,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            reason TEXT NOT NULL,
            committed_at BIGINT NOT NULL
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_message_commands_run ON message_commands(run_id, use_kind)",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS workspace_events (
            event_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            event_seq BIGINT NOT NULL,
            session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
            occurred_at BIGINT NOT NULL,
            event_json TEXT NOT NULL,
            UNIQUE(workspace_id, event_seq)
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE INDEX IF NOT EXISTS idx_workspace_events_replay
        ON workspace_events(workspace_id, event_seq)
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS runtime_fact_outbox (
            fact_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            source_event_seq BIGINT NOT NULL,
            session_id TEXT,
            occurred_at BIGINT NOT NULL,
            fact_kind TEXT NOT NULL CHECK (
                fact_kind IN (
                    'workspace_status_changed',
                    'runtime_status_changed',
                    'run_created',
                    'run_status_changed',
                    'approval_requested',
                    'approval_resolved'
                )
            ),
            fact_json TEXT NOT NULL CHECK (length(fact_json) <= 4096),
            UNIQUE(workspace_id, source_event_seq)
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE INDEX IF NOT EXISTS idx_runtime_fact_outbox_replay
        ON runtime_fact_outbox(workspace_id, source_event_seq)
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS approvals (
            approval_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
            action_id TEXT NOT NULL,
            status TEXT NOT NULL CHECK (
                status IN ('pending', 'approved', 'denied', 'expired', 'cancelled')
            ),
            version BIGINT NOT NULL,
            request_json TEXT NOT NULL,
            resolution_json TEXT,
            resolution_command_json TEXT,
            created_at BIGINT NOT NULL,
            resolved_at BIGINT
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query("CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_messages_timestamp ON messages(timestamp)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_messages_message_id ON messages(message_id)")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_messages_session_created ON messages(session_id, created_timestamp, id)",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_at DESC)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_type ON sessions(session_type)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_parent ON sessions(parent_session_id)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_usage_ledger_session ON usage_ledger(session_id)")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS external_agent_usage_outbox (
            observation_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            source_usage_seq BIGINT NOT NULL UNIQUE,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            message_id TEXT NOT NULL,
            agent_provider TEXT NOT NULL,
            provider_model TEXT NOT NULL,
            input_tokens BIGINT NOT NULL CHECK (input_tokens >= 0),
            output_tokens BIGINT NOT NULL CHECK (output_tokens >= 0),
            cache_read_tokens BIGINT NOT NULL CHECK (cache_read_tokens >= 0),
            cache_write_tokens BIGINT NOT NULL CHECK (cache_write_tokens >= 0),
            observed_at BIGINT NOT NULL,
            CHECK (
                input_tokens > 0 OR output_tokens > 0 OR
                cache_read_tokens > 0 OR cache_write_tokens > 0
            )
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        r#"
        CREATE INDEX IF NOT EXISTS idx_external_agent_usage_outbox_replay
        ON external_agent_usage_outbox(workspace_id, source_usage_seq)
        "#,
    )
    .execute(&mut *tx)
    .await?;
    create_session_tags_table(&mut tx).await?;

    // Keep inventory initialization in the same first-run transaction.
    crate::providers::inventory::create_tables(&mut tx).await?;

    tx.commit().await?;

    Ok(())
}

async fn create_session_tags_table(tx: &mut sqlx::Transaction<'_, Sqlite>) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS session_tags (
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY (session_id, key)
        )
    "#,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_session_tags_key_value ON session_tags(key, value, session_id)",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
