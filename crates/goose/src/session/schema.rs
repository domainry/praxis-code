use anyhow::Result;
use sqlx::{Pool, Sqlite};

#[cfg(feature = "telemetry")]
pub const CURRENT_SCHEMA_VERSION: i32 = 1;

pub(super) async fn create(pool: &Pool<Sqlite>) -> Result<()> {
    // `BEGIN IMMEDIATE` serializes concurrent first-run schema creation.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL DEFAULT '',
            description TEXT NOT NULL DEFAULT '',
            user_set_name BOOLEAN DEFAULT FALSE,
            session_type TEXT NOT NULL DEFAULT 'user',
            working_dir TEXT NOT NULL,
            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            extension_data TEXT DEFAULT '{}',
            total_tokens INTEGER,
            input_tokens INTEGER,
            output_tokens INTEGER,
            cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,
            accumulated_total_tokens INTEGER,
            accumulated_input_tokens INTEGER,
            accumulated_output_tokens INTEGER,
            accumulated_cache_read_tokens INTEGER,
            accumulated_cache_write_tokens INTEGER,
            accumulated_cost REAL,
            schedule_id TEXT,
            recipe_json TEXT,
            user_recipe_values_json TEXT,
            provider_name TEXT,
            model_config_json TEXT,
            goose_mode TEXT NOT NULL DEFAULT 'auto',
            archived_at TIMESTAMP,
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
            created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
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
            created_timestamp INTEGER NOT NULL,
            timestamp TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            tokens INTEGER,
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
            created_timestamp INTEGER NOT NULL,
            model TEXT,
            input_tokens INTEGER,
            output_tokens INTEGER,
            total_tokens INTEGER,
            cache_read_tokens INTEGER,
            cache_write_tokens INTEGER,
            cost REAL,
            cost_source TEXT,
            is_compaction INTEGER DEFAULT 0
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
            created_at INTEGER NOT NULL,
            started_at INTEGER,
            finished_at INTEGER,
            error_json TEXT,
            updated_at INTEGER NOT NULL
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
        CREATE TABLE IF NOT EXISTS workspace_events (
            event_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            event_seq INTEGER NOT NULL,
            session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
            occurred_at INTEGER NOT NULL,
            event_json TEXT NOT NULL,
            UNIQUE(workspace_id, event_seq)
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS code_event_outbox (
            source_event_id TEXT PRIMARY KEY,
            event_type TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            occurred_at INTEGER NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt_at INTEGER NOT NULL,
            delivered_at INTEGER,
            last_error_code TEXT
        )
        "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_code_event_outbox_pending ON code_event_outbox(delivered_at, next_attempt_at, occurred_at)",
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
        CREATE TABLE IF NOT EXISTS approvals (
            approval_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            run_id TEXT NOT NULL REFERENCES runs(run_id) ON DELETE CASCADE,
            action_id TEXT NOT NULL,
            status TEXT NOT NULL CHECK (
                status IN ('pending', 'approved', 'denied', 'expired', 'cancelled')
            ),
            version INTEGER NOT NULL,
            request_json TEXT NOT NULL,
            resolution_json TEXT,
            created_at INTEGER NOT NULL,
            resolved_at INTEGER
        )
    "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS conversation_message_admissions (
            message_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            conversation_revision INTEGER NOT NULL,
            consumption_id TEXT NOT NULL UNIQUE,
            conversation_context_id TEXT NOT NULL UNIQUE,
            decision_id TEXT NOT NULL,
            finding_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            organization_id TEXT NOT NULL,
            user_id TEXT NOT NULL,
            role_key TEXT NOT NULL,
            authorization_revision TEXT NOT NULL,
            capabilities_json TEXT NOT NULL,
            device_id TEXT NOT NULL,
            source TEXT NOT NULL,
            message_digest TEXT NOT NULL,
            attachment_digest TEXT NOT NULL,
            context_digest TEXT NOT NULL,
            policy_revision TEXT NOT NULL,
            detector_release TEXT NOT NULL,
            admission_kind TEXT NOT NULL,
            review_id TEXT NOT NULL,
            admission_token_digest TEXT NOT NULL,
            guard_content TEXT NOT NULL,
            guard_attachments TEXT NOT NULL,
            use_kind TEXT NOT NULL CHECK (use_kind IN ('prompt', 'steer')),
            run_id TEXT NOT NULL,
            status TEXT NOT NULL CHECK (
                status IN (
                    'pending', 'admitted', 'processed', 'blocked',
                    'approval_required', 'quarantined'
                )
            ),
            created_at INTEGER NOT NULL,
            decided_at INTEGER,
            admitted_at INTEGER,
            processed_at INTEGER
        )
        "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS conversation_context_consumptions (
            context_id TEXT PRIMARY KEY,
            message_id TEXT NOT NULL,
            consumed_at INTEGER NOT NULL
        )
        "#,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_conversation_admissions_revision ON conversation_message_admissions(session_id, conversation_revision) WHERE status IN ('admitted', 'processed')",
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_conversation_admissions_session_status ON conversation_message_admissions(session_id, status, conversation_revision)",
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
