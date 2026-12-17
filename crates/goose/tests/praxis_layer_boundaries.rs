use std::fs;
use std::path::{Path, PathBuf};

fn production_source(path: &Path) -> String {
    let source = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    strip_cfg_test_items(&source)
}

fn is_cfg_test_attribute(trimmed: &str) -> bool {
    trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[cfg(all(test,")
}

fn strip_cfg_test_items(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut in_block_comment = 0usize;
    let mut in_string = false;
    let mut raw_string_hashes: Option<usize> = None;

    let mut skipping = false;
    let mut is_use_item = false;
    let mut saw_item_token = false;
    let mut saw_open_brace = false;
    let mut brace_depth = 0usize;

    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if !skipping
            && in_block_comment == 0
            && !in_string
            && raw_string_hashes.is_none()
            && is_cfg_test_attribute(trimmed)
        {
            skipping = true;
            is_use_item = false;
            saw_item_token = false;
            saw_open_brace = false;
            brace_depth = 0;
            let remainder = trimmed
                .split_once(']')
                .map_or("", |(_, remainder)| remainder);
            if remainder.trim().is_empty() {
                continue;
            }
            if advance_cfg_test_skip(
                remainder,
                &mut in_block_comment,
                &mut in_string,
                &mut raw_string_hashes,
                &mut is_use_item,
                &mut saw_item_token,
                &mut saw_open_brace,
                &mut brace_depth,
            ) {
                skipping = false;
            }
            continue;
        }

        if skipping {
            if !saw_open_brace
                && !saw_item_token
                && in_block_comment == 0
                && !in_string
                && raw_string_hashes.is_none()
                && (trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//"))
            {
                continue;
            }
            if advance_cfg_test_skip(
                line,
                &mut in_block_comment,
                &mut in_string,
                &mut raw_string_hashes,
                &mut is_use_item,
                &mut saw_item_token,
                &mut saw_open_brace,
                &mut brace_depth,
            ) {
                skipping = false;
            }
            continue;
        }

        update_lexer_state(
            line,
            &mut in_block_comment,
            &mut in_string,
            &mut raw_string_hashes,
        );
        output.push_str(line);
    }

    output
}

#[allow(clippy::too_many_arguments)]
fn advance_cfg_test_skip(
    text: &str,
    in_block_comment: &mut usize,
    in_string: &mut bool,
    raw_string_hashes: &mut Option<usize>,
    is_use_item: &mut bool,
    saw_item_token: &mut bool,
    saw_open_brace: &mut bool,
    brace_depth: &mut usize,
) -> bool {
    if !*saw_item_token && *in_block_comment == 0 && !*in_string && raw_string_hashes.is_none() {
        let trimmed = text.trim_start();
        if !trimmed.is_empty() && !trimmed.starts_with("#[") && !trimmed.starts_with("//") {
            *saw_item_token = true;
            if trimmed.starts_with("use ")
                || trimmed.starts_with("pub use ")
                || trimmed.starts_with("pub(") && trimmed.contains(") use ")
            {
                *is_use_item = true;
            }
        }
    }

    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if *in_block_comment > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                *in_block_comment += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if *in_string {
            if bytes[i] == b'\\' {
                i += 2;
            } else if bytes[i] == b'"' {
                *in_string = false;
                i += 1;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(hashes) = *raw_string_hashes {
            if bytes[i] == b'"'
                && i + hashes < bytes.len()
                && bytes[i + 1..=i + hashes].iter().all(|&b| b == b'#')
            {
                *raw_string_hashes = None;
                i += 1 + hashes;
            } else {
                i += 1;
            }
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = 1;
            i += 2;
            continue;
        }
        if let Some((hashes, start)) = match_raw_string_start(bytes, i) {
            *raw_string_hashes = Some(hashes);
            i = start;
            continue;
        }
        if bytes[i] == b'"' {
            *in_string = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(next_i) = skip_char_literal(bytes, i) {
                i = next_i;
                continue;
            }
        }

        match bytes[i] {
            b'{' => {
                *brace_depth += 1;
                *saw_open_brace = true;
            }
            b'}' => {
                *brace_depth = brace_depth.saturating_sub(1);
                if *saw_open_brace && *brace_depth == 0 && !*is_use_item {
                    return true;
                }
            }
            b';' if *brace_depth == 0 && (!*saw_open_brace || *is_use_item) => {
                return true;
            }
            _ => {}
        }
        i += 1;
    }

    false
}

fn update_lexer_state(
    text: &str,
    in_block_comment: &mut usize,
    in_string: &mut bool,
    raw_string_hashes: &mut Option<usize>,
) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if *in_block_comment > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                *in_block_comment += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if *in_string {
            if bytes[i] == b'\\' {
                i += 2;
            } else if bytes[i] == b'"' {
                *in_string = false;
                i += 1;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(hashes) = *raw_string_hashes {
            if bytes[i] == b'"'
                && i + hashes < bytes.len()
                && bytes[i + 1..=i + hashes].iter().all(|&b| b == b'#')
            {
                *raw_string_hashes = None;
                i += 1 + hashes;
            } else {
                i += 1;
            }
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = 1;
            i += 2;
            continue;
        }
        if let Some((hashes, start)) = match_raw_string_start(bytes, i) {
            *raw_string_hashes = Some(hashes);
            i = start;
            continue;
        }
        if bytes[i] == b'"' {
            *in_string = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(next_i) = skip_char_literal(bytes, i) {
                i = next_i;
                continue;
            }
        }
        i += 1;
    }
}

fn match_raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let start = if bytes[i] == b'r' {
        i + 1
    } else if i + 1 < bytes.len() && bytes[i] == b'b' && bytes[i + 1] == b'r' {
        i + 2
    } else {
        return None;
    };
    if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
        return None;
    }
    let mut j = start;
    while j < bytes.len() && bytes[j] == b'#' {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'"' {
        Some((j - start, j + 1))
    } else {
        None
    }
}

fn skip_char_literal(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 2 < bytes.len() && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\'' {
        return Some(i + 3);
    }
    if i + 3 < bytes.len() && bytes[i + 1] == b'\\' {
        let mut j = i + 2;
        while j < bytes.len() && j < i + 10 {
            if bytes[j] == b'\'' {
                return Some(j + 1);
            }
            j += 1;
        }
    }
    None
}

fn rust_sources(root: &Path, sources: &mut Vec<PathBuf>) {
    if root.is_file() {
        if root.extension().is_some_and(|extension| extension == "rs") {
            sources.push(root.to_path_buf());
        }
        return;
    }
    for entry in fs::read_dir(root)
        .unwrap_or_else(|error| panic!("failed to list {}: {error}", root.display()))
    {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .is_some_and(|name| name == "tests.rs" || (path.is_dir() && name == "tests"))
        {
            continue;
        }
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

#[test]
fn layer_inventory_is_source_owned_and_names_every_boundary() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let inventory =
        fs::read_to_string(manifest.join("../../docs/praxis-code-layer-boundaries.md")).unwrap();

    for required in [
        "Coding core",
        "Runtime application",
        "Runtime transport",
        "Runtime composition",
        "Enterprise adapter",
        "Coding core contract",
        "Workspace, Git, Shell, Tool Execution and Provider Session",
        "ManagedRuntimeProvider",
        "praxis-node",
        "praxis-control",
        "praxis-protocol",
        "praxis-console",
    ] {
        assert!(inventory.contains(required), "missing boundary: {required}");
    }
}

#[test]
fn guard_verifier_is_confined_to_managed_runtime_composition() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let goose_manifest = fs::read_to_string(manifest.join("Cargo.toml")).unwrap();
    assert!(
        !goose_manifest.contains("praxis-llm-guard"),
        "the goose crate must not link Guard code"
    );

    let cli_manifest = fs::read_to_string(manifest.join("../goose-cli/Cargo.toml")).unwrap();
    assert!(cli_manifest
        .contains("praxis-runtime = [\"acp-http\", \"otel\", \"dep:praxis-llm-guard-admission\"]"));
    assert_eq!(
        cli_manifest.matches("praxis-llm-guard-admission").count(),
        2,
        "praxis-llm-guard-admission must only appear as an optional dependency and under praxis-runtime"
    );
    assert!(cli_manifest.contains(
        "praxis-llm-guard-admission = { git = \"https://github.com/domainry/praxis-llm-guard\", rev = \"622bb7ec0878a2b4760246bcd7259678ad9b67af\", version = \"0.1.0\", optional = true }"
    ));

    let container =
        fs::read_to_string(manifest.join("../../deploy/runtime/Containerfile")).unwrap();
    assert!(container.contains("praxis-runtime"));

    let cli_source = fs::read_to_string(manifest.join("../goose-cli/src/cli.rs")).unwrap();
    assert!(
        cli_source.contains("PRAXIS_ADMISSION_TRUST_BUNDLE_FILE is required for Praxis Runtime")
    );
}

#[test]
fn coding_core_has_no_enterprise_clients_or_reverse_runtime_dependency() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    for relative in [
        "agents",
        "providers",
        "session",
        "message_admission.rs",
        "acp/provider.rs",
        "acp/praxis_workspace.rs",
    ] {
        rust_sources(&source_root.join(relative), &mut sources);
    }

    let forbidden = [
        "ConversationGuard",
        "CodeEventClient",
        "RuntimeUsage",
        "UsageClient",
        "NotificationClient",
        "MonitoringClient",
        "AuditClient",
        "RuntimeApplication",
        "praxis_identity",
        "praxis_secret",
        "praxis_monitoring",
        "praxis_llm_guard",
        "praxis_llm_usage",
        "praxis_console",
    ];
    for path in sources {
        let source = production_source(&path);
        for needle in forbidden {
            assert!(
                !source.contains(needle),
                "Coding Core source {} contains forbidden dependency {needle}",
                path.display()
            );
        }
    }
}

#[test]
fn external_agent_provider_does_not_import_runtime_transport_contract() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    for relative in [
        "providers",
        "acp/provider.rs",
        "acp/coding_agent_authentication.rs",
    ] {
        rust_sources(&source_root.join(relative), &mut sources);
    }

    for path in sources {
        let source = production_source(&path);
        assert!(
            !source.contains("praxis_protocol"),
            "External Agent Provider source {} imports the Runtime transport contract",
            path.display()
        );
    }
}

#[test]
fn runtime_authentication_is_instance_owned_and_explicitly_injected() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let authentication = production_source(&source_root.join("acp/coding_agent_authentication.rs"));
    for forbidden in [
        "RuntimeAuthenticationRegistry",
        "RUNTIME_AUTHENTICATION",
        "runtime_authentication_manager",
        "LazyLock",
    ] {
        assert!(
            !authentication.contains(forbidden),
            "Coding Agent authentication contains process-global state {forbidden}"
        );
    }

    let runtime = production_source(&source_root.join("runtime.rs"));
    assert!(runtime.contains("provider_preparations"));
    assert!(runtime.contains("provider_creation_context"));
    assert!(runtime.contains("workspace_authentication"));

    let provider_registry = production_source(&source_root.join("providers/provider_registry.rs"));
    assert!(provider_registry.contains("ProviderCreationContext"));
    assert!(provider_registry.contains("from_env_with_working_dir_and_context"));

    let codex = production_source(&source_root.join("providers/codex_acp.rs"));
    assert!(codex.contains("context.external_agent_authentication()"));
    assert!(!codex.contains("runtime_authentication_manager"));
}

#[test]
fn managed_runtime_seals_global_configuration_before_external_work() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source_root = manifest.join("src");
    let runtime = production_source(&source_root.join("runtime.rs"));
    let install_boundary = runtime
        .split_once("pub fn install_managed_runtime_process_boundary")
        .map(|(_, body)| body)
        .expect("Praxis Runtime process boundary installer must exist");
    let seal = install_boundary
        .find("Config::install_global_runtime_boundary()?")
        .expect("Praxis Runtime process boundary must seal the global configuration");
    let mark_installed = install_boundary
        .find("MANAGED_RUNTIME_PROCESS_BOUNDARY\n        .set(())")
        .expect("Praxis Runtime process boundary must record installation after sealing");
    assert!(
        seal < mark_installed,
        "Praxis Runtime must seal configuration before marking the process boundary installed"
    );

    let serve = runtime
        .split_once("pub async fn serve")
        .map(|(_, serve)| serve)
        .expect("Praxis Runtime serve entrypoint must exist");
    let boundary_check = serve
        .find("MANAGED_RUNTIME_PROCESS_BOUNDARY.get().is_some()")
        .expect("Praxis Runtime serve must enforce that the process boundary is installed");
    assert!(!serve.contains("RuntimePostgres::start()"));
    let host = serve
        .find("PraxisRuntimeHost::new(")
        .expect("Praxis Runtime must initialize its host");
    assert!(
        boundary_check < host,
        "Praxis Runtime must verify the sealed process boundary before host initialization"
    );

    let cli_main = production_source(&manifest.join("../goose-cli/src/main.rs"));
    let cli_install = cli_main
        .find("goose::runtime::install_managed_runtime_process_boundary()?")
        .expect("goose-cli main must install the managed runtime process boundary");
    let cli_logging = cli_main
        .find("setup_logging(")
        .expect("goose-cli main must initialize logging");
    let cli_entry = cli_main
        .find("cli().await")
        .expect("goose-cli main must dispatch to cli()");
    assert!(
        cli_install < cli_logging && cli_logging < cli_entry,
        "goose-cli must seal the managed runtime boundary before logging or CLI work"
    );

    let config = production_source(&source_root.join("config/base.rs"));
    for required in [
        "install_global_runtime_boundary",
        "install_runtime_overrides(HashMap::new(), HashMap::new())",
        "GLOBAL_CONFIG",
        "ConfigError::RuntimeConfigSealed",
    ] {
        assert!(
            config.contains(required),
            "managed Runtime configuration boundary is missing {required}"
        );
    }
}

#[test]
fn runtime_external_agent_authentication_fails_closed_without_persisting_tokens() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let codex = production_source(&source_root.join("providers/codex_acp.rs"));
    for required in [
        "cli_auth_credentials_store = \"ephemeral\"",
        "mcp_oauth_credentials_store = \"keyring\"",
        "clear_env: runtime",
        "suppress_diagnostic_content: runtime",
    ] {
        assert!(
            codex.contains(required),
            "Codex Runtime authentication is missing {required}"
        );
    }
    assert!(!codex.contains("cli_auth_credentials_store = \"file\""));
    assert!(!codex.contains("mcp_oauth_credentials_store = \"file\""));
    assert!(codex.contains(r#"default_permissions = "praxis-runtime""#));
    assert!(!codex.contains("[permissions.praxis-runtime"));

    let requirements = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/runtime/codex-requirements.toml"),
    )
    .unwrap();
    assert!(requirements.contains(r#"cli_auth_credentials_store = "ephemeral""#));
    assert!(requirements.contains("[permissions.praxis-runtime.filesystem]"));
    for denied_path in [
        "/home/praxis",
        "/var/lib/praxis",
        "/run/praxis-runtime",
        "/run/secrets",
        "/var/run/secrets",
        "/workspaces/.praxis-runtime",
    ] {
        let runtime_rule = format!("\"{denied_path}\" = \"deny\"");
        assert!(
            requirements.contains(&runtime_rule),
            "Codex managed requirements do not deny {denied_path}"
        );
    }
    assert!(requirements
        .contains("\":workspace_roots\" = { \".\" = \"write\", \".praxis\" = \"deny\" }"));

    let authentication = production_source(&source_root.join("acp/coding_agent_authentication.rs"));
    for required in [
        "CODEX_AUTHORIZATION_HOST",
        "CODEX_DEVICE_AUTHORIZATION_PATH",
        "CODEX_BROWSER_AUTHORIZATION_PATH",
        "unique_authorization_parameters",
        "MAX_AUTHORIZATION_URL_BYTES + 1",
        "state.browser_callback_state = None",
    ] {
        assert!(
            authentication.contains(required),
            "Codex authorization admission is missing {required}"
        );
    }

    let transport = production_source(&source_root.join("acp/transport/praxis.rs"));
    for required in [
        "deny_unknown_fields",
        "validate_coding_agent_oauth_callback",
        "ValidatedCodingAgentOAuthCallback",
        "forwarded_query",
    ] {
        assert!(
            transport.contains(required),
            "Codex OAuth callback boundary is missing {required}"
        );
    }
}

#[test]
fn coding_core_has_no_enterprise_identity_or_policy_decisions() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    for relative in [
        "agents",
        "providers",
        "session",
        "message_admission.rs",
        "acp/provider.rs",
        "acp/praxis_workspace.rs",
    ] {
        rust_sources(&source_root.join(relative), &mut sources);
    }

    let forbidden = [
        "tenant_id",
        "tenantId",
        "TenantId",
        "organization_id",
        "organizationId",
        "OrganizationId",
        "enterprise_role",
        "enterpriseRole",
        "EnterpriseRole",
        "budget_policy",
        "budgetPolicy",
        "BudgetPolicy",
    ];
    for path in sources {
        let source = production_source(&path);
        for needle in forbidden {
            assert!(
                !source.contains(needle),
                "Coding Core source {} contains Enterprise identity or policy field {needle}",
                path.display()
            );
        }
    }
}

#[test]
fn removed_enterprise_modules_cannot_reappear_as_runtime_dependencies() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for removed in [
        "conversation_guard.rs",
        "conversation_guard_api.rs",
        "runtime_usage.rs",
        "code_events.rs",
        "providers/canonical_cost.rs",
    ] {
        assert!(
            !source_root.join(removed).exists(),
            "removed Enterprise module reappeared: {removed}"
        );
    }
}

#[test]
fn runtime_transport_only_reaches_core_through_runtime_application() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let transport = production_source(&source_root.join("acp/transport/praxis.rs"));

    assert!(transport.contains("runtime_application()"));
    for forbidden in [
        "StateMachineServices",
        ".services()",
        "session_manager.storage",
        "submit_tool_confirmation",
        "praxis_engine",
    ] {
        assert!(
            !transport.contains(forbidden),
            "Runtime transport bypasses RuntimeApplication through {forbidden}"
        );
    }
}

#[test]
fn runtime_application_does_not_interpret_enterprise_identity_or_policy() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let application = production_source(&source_root.join("acp/server/praxis_http.rs"));

    assert!(application.contains("admission_artifact"));
    for forbidden in [
        "tenant_id",
        "organization_id",
        "user_id",
        "enterprise_role",
        "budget_policy",
    ] {
        assert!(
            !application.contains(forbidden),
            "RuntimeApplication interprets Enterprise field {forbidden}"
        );
    }
    assert!(!application.contains("trusted_device_required"));
    assert!(!application.contains("DurableApprovalRisk"));
}

#[test]
fn acp_initialization_does_not_log_arbitrary_client_metadata() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let server = production_source(&source_root.join("acp/server.rs"));

    assert!(server.contains("debug!(\"initialize request\")"));
    assert!(!server.contains("debug!(?args, \"initialize request\")"));
}

#[test]
fn acp_load_session_does_not_log_mcp_credentials_or_client_metadata() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let load_session = production_source(&source_root.join("acp/server/load_session.rs"));

    assert!(load_session.contains("debug!(\"load session request\")"));
    assert!(!load_session.contains("debug!(?args, \"load session request\")"));
}

#[test]
fn provider_logs_do_not_emit_credentials_or_agent_control_payloads() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/providers");
    let github_copilot = production_source(&source_root.join("githubcopilot.rs"));
    let cursor_agent = production_source(&source_root.join("cursor_agent.rs"));

    assert!(!source_root.join("claude_code.rs").exists());
    assert!(!source_root.join("gemini_cli.rs").exists());
    assert!(!github_copilot.contains("copilot token response: {}"));
    assert!(!cursor_agent.contains("Line {}: {}"));
}

#[test]
fn gen_ai_telemetry_cannot_capture_prompt_or_tool_payloads() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let telemetry = production_source(&source_root.join("agents/gen_ai_telemetry.rs"));

    for forbidden in [
        "capture_message_content",
        "CAPTURE_MESSAGE_CONTENT_ENV",
        "OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT",
        "record_tool_arguments",
        "record_tool_result",
        "std::env::var",
        "gen_ai.tool.call.arguments",
        "gen_ai.tool.call.result",
        "gen_ai.input.messages",
        "gen_ai.output.messages",
        "gen_ai.response.model",
        "gen_ai.response.finish_reasons",
        "gen_ai.response.id",
        "gen_ai.request.id",
        "recipe.title",
    ] {
        assert!(
            !telemetry.contains(forbidden),
            "GenAI telemetry contains prompt, tool-payload, or high-sensitivity field {forbidden}"
        );
    }

    let mut agent_sources = Vec::new();
    rust_sources(&source_root.join("agents"), &mut agent_sources);
    for path in agent_sources {
        let source = production_source(&path);
        for forbidden in [
            "OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT",
            "gen_ai.tool.call.arguments",
            "gen_ai.tool.call.result",
            "gen_ai.input.messages",
            "gen_ai.output.messages",
        ] {
            assert!(
                !source.contains(forbidden),
                "Agent source {} captures prompt or tool payload telemetry through {forbidden}",
                path.display()
            );
        }
    }
}

#[test]
fn provider_failures_do_not_persist_or_log_upstream_error_text() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let inventory = production_source(&source_root.join("providers/inventory/mod.rs"));
    let provider_routes = production_source(&source_root.join("acp/server/providers.rs"));
    let dispatch = production_source(&source_root.join("acp/server/dispatch.rs"));
    let reply_parts = production_source(&source_root.join("agents/reply_parts.rs"));

    assert!(inventory.contains("PROVIDER_INVENTORY_REFRESH_ERROR"));
    assert!(!provider_routes.contains("refresh_error = %error_message"));
    assert!(!dispatch.contains("refresh_error = %error_message"));
    assert!(!reply_parts.contains("max_retries, error"));
}

#[test]
fn provider_management_never_returns_secret_prefixes_or_raw_failures() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let providers = production_source(&repository.join("crates/goose/src/acp/server/providers.rs"));
    let declarative =
        production_source(&repository.join("crates/goose/src/config/declarative_providers.rs"));
    let cli = production_source(&repository.join("crates/goose-cli/src/commands/configure.rs"));

    assert!(providers.contains("const SECRET_MASK: &str = \"********\""));
    assert!(providers.contains("headers: HashMap::new()"));
    assert!(providers.contains("Custom provider headers require secret-backed configuration"));
    assert!(providers.contains("apiUrl must not contain credentials"));
    for forbidden in [
        "SECRET_MASK_PREFIX_LEN",
        "format!(\"{prefix}...\")",
        "headers: config.headers.clone()",
        "Ok(Err(error)) => (false, Some(error.to_string()))",
        "ProviderError::Authentication(error)",
        "Failed to fetch provider supported models: {error}",
        "Invalid provider secret id: '{}'",
        "Failed to open browser: {}",
        "Failed to send device code notification: {}",
    ] {
        assert!(
            !providers.contains(forbidden),
            "Provider management contains a credential or diagnostic leak path {forbidden}"
        );
    }
    assert!(declarative.contains("fn reject_unsecured_custom_headers"));
    assert_eq!(
        declarative
            .matches("reject_unsecured_custom_headers(")
            .count()
            - declarative
                .matches("fn reject_unsecured_custom_headers(")
                .count(),
        4,
        "Custom provider headers must be rejected at persist, create, update and load"
    );
    assert!(!cli.contains("collect_custom_headers"));
}

#[test]
fn oauth_failures_do_not_emit_remote_response_content() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let oauth = production_source(&source_root.join("oauth/mod.rs"));
    let provider_oauth = production_source(&source_root.join("providers/oauth.rs"));
    let device_flow = production_source(&source_root.join("providers/oauth_device_flow.rs"));
    let chatgpt = production_source(&source_root.join("providers/chatgpt_codex.rs"));
    assert!(!source_root.join("providers/gemini_oauth.rs").exists());
    let huggingface = production_source(&source_root.join("providers/huggingface_auth.rs"));
    let kimi = production_source(&source_root.join("providers/kimicode.rs"));
    let xai = production_source(&source_root.join("providers/xai_oauth.rs"));
    let vertex = production_source(&source_root.join("providers/gcpvertexai.rs"));

    assert!(!oauth.contains("Token refresh failed: {}"));
    assert!(!provider_oauth.contains("err_text"));
    assert!(!device_flow.contains("body: String"));
    assert!(device_flow.contains("invalid_grant: bool"));
    assert!(!chatgpt.contains("Token refresh failed, will re-authenticate: {}"));
    assert!(!huggingface.contains("status,\n            text"));
    assert!(!kimi.contains("token refresh failed: {}"));
    assert!(!kimi.contains("let details = error.to_string()"));
    assert!(!xai.contains("xAI token refresh failed ({status}): {body}"));
    assert!(!xai.contains("xAI device token exchange failed ({}): {}"));
    assert!(!vertex.contains("gcloud token exchange failed ({e})"));
    assert!(!vertex.contains("reloading gcloud credentials failed: {reload_error}"));
}

#[test]
fn remaining_oauth_provider_mcp_and_skill_diagnostics_are_low_sensitivity() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let oauth = production_source(&repository.join("crates/goose/src/oauth/mod.rs"));
    let gcp = production_source(&repository.join("crates/goose/src/providers/gcpvertexai.rs"));
    let scanner = production_source(&repository.join("crates/goose/src/security/scanner.rs"));
    let skills = production_source(&repository.join("crates/goose/src/skills/mod.rs"));
    let acp_provider = production_source(&repository.join("crates/goose/src/acp/provider.rs"));
    let telegram = production_source(&repository.join("crates/goose/src/gateway/telegram.rs"));
    assert!(!repository
        .join("crates/goose/src/providers/gemini_oauth.rs")
        .exists());
    let cli_builder =
        production_source(&repository.join("crates/goose-cli/src/session/builder.rs"));
    let extension_config =
        production_source(&repository.join("crates/goose/src/config/extensions.rs"));
    let mcp = production_source(&repository.join("crates/goose-mcp/src/lib.rs"));
    let mcp_runner =
        production_source(&repository.join("crates/goose-mcp/src/mcp_server_runner.rs"));

    for forbidden in [
        "announce_authorization_url",
        "authorize manually at: {}",
        "name, authorization_url",
        "[OAuth:{}] {}",
    ] {
        assert!(
            !oauth.contains(forbidden),
            "OAuth diagnostics expose authorization context through {forbidden}"
        );
    }
    assert!(oauth.contains("OAuth authorization timed out waiting for the local callback"));
    assert!(!gcp.contains("{details}"));
    assert!(!scanner.contains("classifier scan failed: {:#}"));
    assert!(!skills.contains("Skill name '{}'"));
    assert!(!skills.contains("Skill at '{}'"));
    assert!(!acp_provider.contains("tracing::debug!(method"));
    assert!(!telegram.contains("description: Option<String>"));
    assert!(!telegram.contains(".description"));
    assert!(!cli_builder.contains("Using model: {}"));
    assert!(!cli_builder.contains("Failed to store recipe on session: {}"));
    assert!(!cli_builder.contains("render_error(&format!"));
    assert!(!cli_builder.contains("render_error(&e.to_string())"));
    assert!(!cli_builder.contains("Invalid --extension value '{}'"));
    assert!(!cli_builder.contains("truncate_with_ellipsis"));
    assert!(cli_builder.contains("sanitize_terminal_line(&session.working_dir.display()"));
    assert!(!extension_config.contains("'{}': SSE is unsupported"));
    assert!(!mcp.contains("error = %e"));
    assert!(!mcp_runner.contains("serving error: {:?}"));
}

#[test]
fn runtime_metrics_use_only_closed_low_cardinality_dimensions() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let metrics = production_source(&source_root.join("session/runtime_metrics.rs"));

    for required in [
        "struct RuntimeMetrics",
        "enum RuntimeOperation",
        "fn run_status",
        "fn approval_status",
        "fn workspace_event_kind",
        "histogram.praxis.code_runtime_operation_duration_ms",
    ] {
        assert!(
            metrics.contains(required),
            "Runtime metrics is missing {required}"
        );
    }
    for forbidden in [
        "workspace_id =",
        "session_id =",
        "run_id =",
        "approval_id =",
        "message_id =",
        "provider_model =",
        "prompt =",
        "tool_payload =",
        "error =",
    ] {
        assert!(
            !metrics.contains(forbidden),
            "Runtime metric dimensions contain high-cardinality or sensitive field {forbidden}"
        );
    }
}

#[test]
fn runtime_errors_do_not_persist_or_reflect_untrusted_diagnostics() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let server = production_source(&source_root.join("acp/server.rs"));
    let http = production_source(&source_root.join("acp/server/praxis_http.rs"));
    let transport = production_source(&source_root.join("acp/transport/praxis.rs"));
    let load_session = production_source(&source_root.join("acp/server/load_session.rs"));
    let services = production_source(&source_root.join("agents/services.rs"));
    let active_run = production_source(&source_root.join("agents/active_run.rs"));

    for forbidden in [
        "message: error.to_string()",
        "Error getting agent reply: {error}",
        "internal_error().data(e.to_string())",
        "internal_error().data(format!(\"{context}: {e}\"))",
        "invalid_params().data(e.to_string())",
        "Failed to update thinking effort: {error:#}",
    ] {
        assert!(
            !server.contains(forbidden),
            "ACP Runtime error sink reflects untrusted diagnostics through {forbidden}"
        );
    }
    assert!(!load_session.contains("message: error.to_string()"));
    assert!(!load_session.contains("?error"));
    assert!(!load_session.contains("%error"));
    assert!(!services.contains("message: error.to_string()"));
    assert!(!active_run.contains("Persistence { message: String }"));
    assert!(active_run.contains("Persistence,"));
    assert!(!server.contains("warn!(session_id, ?error"));
    assert!(!server.contains("approval_id = %approval_id.0, %error"));
    for source in [&server, &http] {
        assert!(!source.contains("status = error.status()"));
    }
    for forbidden in [
        "message_id,\n                        code = error.code()",
        "\"status\": error.status()",
    ] {
        assert!(
            !server.contains(forbidden),
            "ACP admission sink exposes a request identifier or adapter status through {forbidden}"
        );
    }
    for forbidden in ["guard_unavailable", "Conversation Guard"] {
        assert!(
            !transport.contains(forbidden),
            "Runtime transport contains stale Enterprise coupling {forbidden}"
        );
    }
    assert!(transport.contains("fn praxis_error("));
    assert!(!transport.contains("praxis_code =="));
    assert!(!transport.contains("unwrap_or(&error.message)"));
    assert!(transport.contains("Some(\"admission_unavailable\" | \"admission_internal_error\")"));
}

#[test]
fn recipe_errors_do_not_emit_content_paths_or_parser_diagnostics() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let recipe = production_source(&source_root.join("acp/server/recipe/mod.rs"));

    for required in [
        "Recipe deeplink is invalid",
        "Recipe content is invalid",
        "Save recipe request is invalid",
    ] {
        assert!(
            recipe.contains(required),
            "Recipe ACP error mapping is missing stable message {required}"
        );
    }
    for forbidden in [
        "strip_error_location",
        "err.to_string()",
        "e.to_string()",
        "data(format!(\"recipe:",
        "data(format!(\"deeplink:",
        "data(format!(\"recipeDeeplink:",
        "data(format!(\"recipe not found:",
        "emit_error(\"recipe_encode_failed\", &",
        "emit_error(\"recipe_decode_failed\", &",
        "emit_error(\"recipe_schedule_failed\", &",
    ] {
        assert!(
            !recipe.contains(forbidden),
            "Recipe ACP error sink contains untrusted diagnostic path {forbidden}"
        );
    }
}

#[test]
fn scheduler_and_config_errors_do_not_emit_secrets_or_user_content() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let schedule = production_source(&source_root.join("acp/server/schedule.rs"));
    let scheduler = production_source(&source_root.join("scheduler/full.rs"));
    let scheduler_errors = production_source(&source_root.join("scheduler/common.rs"));
    let config = production_source(&source_root.join("acp/server/config.rs"));
    let new_session = production_source(&source_root.join("acp/server/new_session.rs"));

    assert!(scheduler_errors.contains("JobCancelled"));
    assert!(scheduler.contains("SchedulerError::JobCancelled"));
    assert!(!schedule.contains("was successfully cancelled"));
    for forbidden in [
        ".data(error.to_string())",
        ".data(e.to_string())",
        "format!(\"recipe: {e}\")",
        "resource_not_found(Some",
        "Invalid cron expression: {message}",
        "Error running schedule: {error}",
    ] {
        assert!(
            !schedule.contains(forbidden),
            "Schedule ACP error sink contains untrusted diagnostic path {forbidden}"
        );
    }
    for forbidden in [
        "recipe_name =",
        "recipe_version =",
        "emit_error(\"scheduler_job_failed\", &",
        "Failed to persist job status: {}",
        "Failed to parse {}: {}",
        "Recipe file {} not found",
        "Error in services stream: {}",
    ] {
        assert!(
            !scheduler.contains(forbidden),
            "Scheduler telemetry contains sensitive or high-cardinality field {forbidden}"
        );
    }
    assert!(config.contains("const SECRET_MASK: &str = \"********\""));
    assert!(config.contains("fn mask_secret(_secret: serde_json::Value)"));
    assert!(!config.contains("SECRET_MASK_SHOW_LEN"));
    assert!(!config.contains("Invalid gooseThinkingEffort: {err}"));
    assert!(new_session.contains("Enabled extensions are invalid"));
    assert!(!new_session.contains("enabledExtensions: {e}"));
}

#[test]
fn tool_session_and_dispatch_errors_do_not_reflect_internal_diagnostics() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let tools = production_source(&source_root.join("acp/server/tools.rs"));
    let sessions = production_source(&source_root.join("acp/server/manage_sessions.rs"));
    let dispatch = production_source(&source_root.join("acp/server/custom_dispatch.rs"));

    for forbidden in [
        "internal_error().data(e.to_string())",
        "Session not found: {}",
        "resource_not_found(Some(session_id.to_string()))",
    ] {
        assert!(
            !tools.contains(forbidden),
            "Tool management reflects internal data through {forbidden}"
        );
        assert!(
            !sessions.contains(forbidden),
            "Session management reflects internal data through {forbidden}"
        );
    }
    assert!(!sessions.contains("Session not found: {session_id}"));
    assert!(!dispatch.contains("internal_error().data(e.to_string())"));
    assert!(!dispatch.contains("tracing::error!(method"));
    assert!(tools.contains("Tool result could not be encoded"));
    assert!(sessions.contains("Session could not be renamed"));
    assert!(dispatch.contains("Recipe response could not be encoded"));
}

#[test]
fn acp_management_modules_do_not_reflect_names_ids_or_parser_errors() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/acp/server");
    let modules = [
        "prompts.rs",
        "apps.rs",
        "extensions.rs",
        "dictation.rs",
        "elicitation.rs",
        "slash_commands.rs",
        "agent_mentions.rs",
        "sources.rs",
    ];
    let forbidden = [
        "Session not found:",
        "Prompt template '{name}'",
        "Failed to update prompt",
        "App '{}' not found",
        "Extension '{}' not found",
        "Duplicate session extension key",
        "Unknown provider:",
        "Unsupported format:",
        "Failed to parse ACP elicitation schema:",
        "session_id = %session_id",
        "elicitation_id = %elicitation_id",
        "error = %error",
        "Project \"{project_id}\"",
    ];

    for module in modules {
        let source = production_source(&source_root.join(module));
        for needle in forbidden {
            assert!(
                !source.contains(needle),
                "ACP management module {module} reflects untrusted value through {needle}"
            );
        }
    }
}

#[test]
fn main_acp_boundary_does_not_reflect_ids_inputs_or_upstream_diagnostics() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/acp");
    let server = production_source(&source_root.join("server.rs"));
    let response_builder = production_source(&source_root.join("response_builder.rs"));

    for forbidden in [
        "Failed to resolve provider: {}",
        "Failed to resolve model: {}",
        "Session not found: {}",
        "resource_not_found(Some(session_id.to_string()))",
        "session already has active run `{run_id}`",
        "Unknown provider inventory: {}",
        "Invalid mode: {}",
        "debug!(?args, \"cancel request\")",
        "session_id = %session_id",
        "error = %error",
        "tag {key} must be a string",
    ] {
        assert!(
            !server.contains(forbidden),
            "Main ACP boundary reflects untrusted or high-cardinality data through {forbidden}"
        );
    }
    assert!(server.contains("Session was not found"));
    assert!(server.contains("Provider inventory is unavailable"));
    assert!(server.contains("Mode is invalid"));
    assert!(!server.contains("serde_json::Value::Object(request.arguments.clone())"));
    assert!(!server.contains("request.prompt.clone().unwrap_or_else"));
    assert!(server.contains("build_tool_request_fact"));
    assert!(!response_builder.contains("Failed to parse GooseMode variant: {}"));
    assert!(response_builder.contains("Failed to build mode options"));
}

#[test]
fn remaining_acp_public_errors_do_not_reflect_client_or_provider_values() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = [
        "acp/server/new_session.rs",
        "acp/server/execution_evidence.rs",
        "acp/server/load_session.rs",
        "acp/server/live_voice.rs",
        "acp/server/config.rs",
        "acp/server/providers.rs",
        "acp/server/praxis_http.rs",
    ]
    .map(|path| production_source(&source_root.join(path)));
    let forbidden = [
        "client-owned session metadata: {key}",
        "{key} must be a boolean",
        "{field} is invalid",
        "Session not found: {}",
        ".data(error)",
        "Unknown provider: {provider_id}",
        "Provider is not configured: {provider_id}",
        "Model '{model_id}' is not available",
        "Missing preference definition for {key:?}",
        "{field} cannot be empty",
        "Session already has active Run {run_id}",
        "error.to_string().contains(\"Provider not found\")",
        "anyhow::anyhow!(error.to_string())",
    ];
    for source in sources {
        for needle in forbidden {
            assert!(
                !source.contains(needle),
                "ACP public error reflects untrusted value through {needle}"
            );
        }
    }

    let provider = production_source(&source_root.join("acp/provider.rs"));
    for forbidden in [
        "error.to_string()",
        "format!(\"ACP {method} failed: {error}\")",
        "format!(\"ACP {} failed: {err}\"",
        "Failed to set ACP model option: {error}",
        "Failed to set ACP effort option: {error}",
        "Agent rejected thinking effort '{value}'",
        "agent returned no model config_options",
    ] {
        assert!(
            !provider.contains(forbidden),
            "External Agent public error reflects diagnostics through {forbidden}"
        );
    }
    let declarative = production_source(&source_root.join("config/declarative_providers.rs"));
    assert!(!declarative.contains("Provider not found: {}"));
    assert!(declarative.contains("pub struct ProviderNotFound"));
}

#[test]
fn external_agent_transport_logs_do_not_emit_payloads_ids_or_failures() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/acp");
    let provider = production_source(&source_root.join("provider.rs"));
    let authentication = production_source(&source_root.join("coding_agent_authentication.rs"));

    for forbidden in [
        "tracing::error!(%error",
        "session_id = %session_id",
        "error = %e",
        "error = %error",
        "AcpClientLoop thread panicked: {error:?}",
        "AcpClientLoop thread panicked: {e:?}",
        "name = http.name",
        "name = sse.name",
    ] {
        assert!(
            !provider.contains(forbidden),
            "External Agent transport log emits unsafe field through {forbidden}"
        );
    }
    assert!(!authentication.contains("tracing::error!(%error"));
    assert!(authentication.contains("Codex browser bridge rejected an authorization request"));
}

#[test]
fn runtime_composition_diagnostics_are_stable_and_low_cardinality() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let dispatch = production_source(&source_root.join("acp/server/dispatch.rs"));
    let new_session = production_source(&source_root.join("acp/server/new_session.rs"));
    let services = production_source(&source_root.join("agents/services.rs"));
    let inventory = production_source(&source_root.join("providers/inventory/mod.rs"));

    for forbidden in [
        "session_id = %session_id",
        "error = ?error",
        "error = %error",
        "error.to_string()",
        "provider = %refresh_provider_id",
        "Unsupported config option: {}",
        "method = %router.method()",
        "id = %router.id()",
    ] {
        assert!(
            !dispatch.contains(forbidden),
            "ACP dispatch diagnostic emits unsafe field through {forbidden}"
        );
    }
    assert!(!new_session.contains("%error"));
    assert!(new_session.contains("Failed to delete session during new-session cleanup"));
    for forbidden in [
        "format!(\"{context}: {error}\")",
        "Failed to submit elicitation response: {}",
        "Failed to generate session description: {}",
        "Session {} has no conversation",
        "Provider rejected mode update: {e}",
        "Invalid thinking effort: {effort}",
        "Session provider '{}' unavailable",
        "invalid model {}",
    ] {
        assert!(
            !services.contains(forbidden),
            "Runtime composition diagnostic emits unsafe field through {forbidden}"
        );
    }
    for forbidden in [
        "provider = %provider_id",
        "context = %context",
        "error = %error",
        "error = %store_error",
        "anyhow::anyhow!(error.to_string())",
    ] {
        assert!(
            !inventory.contains(forbidden),
            "Provider inventory diagnostic emits unsafe field through {forbidden}"
        );
    }
}

#[test]
fn model_tool_hook_and_langfuse_logs_do_not_emit_sensitive_diagnostics() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let hooks = production_source(&source_root.join("hooks/mod.rs"));
    for forbidden in [
        "command = %command",
        "plugin = %rule.plugin_name",
        "path = %hooks_path.display()",
        "error = %err",
        "error = %format!(\"{err:#}\")",
        "String::from_utf8_lossy(&run.output.stderr)",
        "goose.hook.plugin",
        "session.id = %session_id",
        "hook `{raw_command}` timed out",
        "spawning hook `{command}`",
    ] {
        assert!(
            !hooks.contains(forbidden),
            "Hook telemetry emits sensitive field through {forbidden}"
        );
    }

    let langfuse = production_source(&source_root.join("tracing/langfuse_layer.rs"));
    for forbidden in [
        "error.msg = %e",
        "id = %error.id",
        "message = error.message",
        "error = ?error.error",
        "response.text()",
        "Invalid base URL: {e}",
    ] {
        assert!(
            !langfuse.contains(forbidden),
            "Langfuse failure telemetry emits remote diagnostics through {forbidden}"
        );
    }

    for (path, forbidden) in [
        ("providers/chatgpt_codex.rs", "error = %message"),
        ("providers/cursor_agent.rs", "error = %error"),
        ("tool_inspection.rs", "error = %e"),
        ("agents/state_machine/ops_auto_effort.rs", "%error"),
        ("model_catalog.rs", "%error"),
    ] {
        let source = production_source(&source_root.join(path));
        assert!(
            !source.contains(forbidden),
            "Sensitive model/tool diagnostic remains in {path} through {forbidden}"
        );
    }
}

#[test]
fn runtime_application_uses_the_typed_local_state_port() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let application = production_source(&source_root.join("acp/server/praxis_http.rs"));
    let execution_evidence =
        production_source(&source_root.join("acp/server/execution_evidence.rs"));
    let server_factory = production_source(&source_root.join("acp/server_factory.rs"));
    let composition = production_source(&source_root.join("acp/server.rs"));
    let services = production_source(&source_root.join("agents/services.rs"));
    let port = production_source(&source_root.join("session/runtime_local_state.rs"));

    assert!(application.contains("self.local_state"));
    assert!(composition.contains("local_state: RuntimeLocalState"));
    assert!(port.contains("struct RuntimeLocalState"));
    for forbidden in [".storage()", "sqlx::", ".pool()"] {
        assert!(
            !application.contains(forbidden),
            "RuntimeApplication bypasses its typed local-state port through {forbidden}"
        );
        assert!(
            !execution_evidence.contains(forbidden),
            "Execution Evidence bypasses its typed local-state port through {forbidden}"
        );
    }
    assert!(execution_evidence.contains("&self.services.local_state"));
    assert!(server_factory.contains("services.local_state.recover_incomplete_runs()"));
    assert!(!server_factory.contains(".storage()"));
    for forbidden in ["pub(crate) fn storage", "pub(crate) fn pool"] {
        assert!(
            !port.contains(forbidden),
            "Runtime local-state port exposes its database adapter through {forbidden}"
        );
    }
    assert_eq!(
        composition.matches(".storage()").count(),
        2,
        "ACP composition may only initialize SQLite and Provider Inventory"
    );
    for forbidden in [
        "let storage = self.services.session_manager.storage()",
        ".storage()\n            .transition_run",
        ".storage()\n            .finish_run",
        ".storage()\n            .append_workspace_event",
        ".storage()\n            .create_approval",
        ".storage()\n                    .resolve_approval",
        ".storage()\n                .commit_message_prompt_handoff",
        ".storage()\n                .commit_message_steer_handoff",
    ] {
        assert!(
            !composition.contains(forbidden),
            "ACP execution bypasses typed local state through {forbidden}"
        );
    }
    assert!(!services.contains(".storage()\n                .create_run"));
    assert!(services.contains("self\n                .local_state\n                .create_run"));
}

#[test]
fn runtime_fact_outbox_is_atomic_local_and_low_sensitivity() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let facts = production_source(&source_root.join("session/runtime_fact_outbox.rs"));
    let durable = production_source(&source_root.join("session/durable.rs"));
    let schema = production_source(&source_root.join("session/schema.rs"));
    let transport = production_source(&source_root.join("acp/server/praxis_http.rs"));

    for required in [
        "WorkspaceEventData::AgentSessionUpdate(_) => return None",
        "MAXIMUM_RUNTIME_FACT_BYTES",
        "source_event_seq",
        "runtime_fact_outbox",
        "append_runtime_fact_in_transaction(tx, &event).await?",
    ] {
        assert!(
            facts.contains(required) || durable.contains(required) || schema.contains(required),
            "Runtime fact Outbox is missing {required}"
        );
    }

    for forbidden_projection in [
        "change.reason",
        "run.error",
        "change.error",
        "request.title",
        "request.description",
        "resolution.resolved_by_device_id",
        "update.body",
    ] {
        assert!(
            !facts.contains(forbidden_projection),
            "Runtime fact Outbox projects sensitive source field {forbidden_projection}"
        );
    }

    assert_eq!(durable.matches("INSERT INTO workspace_events").count(), 1);
    assert_eq!(facts.matches("INSERT INTO runtime_fact_outbox").count(), 1);
    assert!(schema.contains("CHECK (length(fact_json) <= 4096)"));
    assert!(!transport.contains("get_fact_outbox"));
    assert!(!transport.contains("runtime_fact_outbox"));
}

#[test]
fn external_agent_usage_outbox_is_untrusted_atomic_and_route_separated() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let outbox = production_source(&source_root.join("session/external_agent_usage_outbox.rs"));
    let storage = production_source(&source_root.join("session/session_manager.rs"));
    let usage = production_source(&source_root.join("agents/state_machine/usage.rs"));
    let transport = production_source(&source_root.join("acp/server/praxis_http.rs"));

    for required in [
        "ProviderExecutionRoute::ExternalAgent",
        "prepare_external_agent_usage_observation",
        "append_external_agent_usage_observation",
        "External Agent usage observation conflicts with an existing source binding",
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ] {
        assert!(
            outbox.contains(required) || storage.contains(required) || usage.contains(required),
            "External Agent Usage Outbox is missing {required}"
        );
    }
    for forbidden in [
        "tenant_id",
        "user_id",
        "runtime_id",
        "provider_cost",
        "pricing_revision",
        "usage_trusted",
        "provider_payload",
        "credential",
    ] {
        assert!(
            !outbox.contains(forbidden),
            "External Agent Usage Outbox contains Enterprise or sensitive field {forbidden}"
        );
    }
    assert!(!transport.contains("external_agent_usage_outbox"));
    assert!(!transport.contains("get_external_agent_usage_outbox"));
}

#[test]
fn runtime_composition_does_not_switch_on_external_agent_provider_names() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let runtime = production_source(&source_root.join("runtime.rs"));

    for provider in [
        "codex-acp",
        "claude-acp",
        "copilot-acp",
        "amp-acp",
        "pi-acp",
    ] {
        assert!(
            !runtime.contains(provider),
            "Runtime composition contains Provider-name branch for {provider}"
        );
    }
    assert!(runtime.contains("managed_runtime()"));
    assert!(runtime.contains("ProviderExecutionRoute::ExternalAgent"));
    assert!(!runtime.contains("runs_own_tool_loop"));

    for core_relative in [
        "runtime_gateway.rs",
        "acp/server.rs",
        "session/session_manager.rs",
        "session/durable.rs",
    ] {
        let source = production_source(&source_root.join(core_relative));
        for provider in [
            "\"codex-acp\"",
            "\"claude-acp\"",
            "\"copilot-acp\"",
            "\"amp-acp\"",
            "\"pi-acp\"",
        ] {
            assert!(
                !source.contains(provider),
                "Generic core file {core_relative} contains Provider-name branch for {provider}"
            );
        }
    }
}

#[test]
fn acp_and_mcp_app_proxy_do_not_expose_long_term_credentials() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let authentication = production_source(&source_root.join("acp/transport/auth.rs"));
    assert!(authentication.contains("fn query_contains_credential"));
    assert!(
        authentication
            .matches("query_contains_credential(&request)")
            .count()
            >= 4,
        "all ACP and Praxis authentication middlewares must reject query-string credentials"
    );
    assert!(authentication.contains("return Err(StatusCode::UNAUTHORIZED)"));

    let proxy = production_source(&source_root.join("acp/mcp_app_proxy.rs"));
    for required in [
        "PROXY_SESSION_TTL_SECS",
        "strict_query_uuid",
        "strict_header_uuid",
        "sessions.remove(&ticket)",
        "guest_uploads.remove(&upload_ticket)",
        "guests.remove(&ticket)",
        "ConnectInfo(peer_addr)",
        "peer_addr_is_loopback",
        "build_guest_csp",
        "sandbox allow-scripts",
        "PromptSourcePolicy::inspect",
        "requests_external_capability",
    ] {
        assert!(
            proxy.contains(required),
            "MCP app proxy is missing {required}"
        );
    }
    for forbidden in [
        "spawn_guest_server",
        "StoreGuestBody",
        "TcpListener",
        "/mcp-app-guest",
        "?secret=",
    ] {
        assert!(
            !proxy.contains(forbidden),
            "MCP app proxy contains retired credential or second-server path {forbidden}"
        );
    }

    let template =
        fs::read_to_string(source_root.join("acp/templates/mcp_app_proxy.html")).unwrap();
    for required in [
        "UPLOAD_TICKET",
        "X-MCP-App-Ticket",
        "bridgeMessageAllowed",
        "iframe.setAttribute('sandbox', 'allow-scripts')",
        "event.origin !== 'null'",
        "window.history.replaceState",
        "buildGuestTarget",
        "credentials: 'omit'",
    ] {
        assert!(
            template.contains(required),
            "MCP app proxy template is missing {required}"
        );
    }
    assert_eq!(
        template.matches("fetch(").count(),
        1,
        "MCP app proxy template may only fetch its single-use guest upload endpoint"
    );
    assert!(template.contains("fetch('/mcp-app-proxy/guests'"));
    for forbidden in ["secret", "/mcp-app-guest", "allow-same-origin"] {
        assert!(
            !template.contains(forbidden),
            "MCP app proxy template contains retired unsafe behavior {forbidden}"
        );
    }

    let transport = production_source(&source_root.join("acp/transport/mod.rs"));
    assert!(!transport.contains("allow_origin(Any)"));
    assert!(transport.contains("aux_cors_layer(policy: AcpOriginPolicy)"));
    assert!(transport.contains("policy.origin_allowed(origin)"));
}

#[test]
fn native_model_and_external_agent_routes_are_type_separated() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let provider_base = production_source(&source_root.join("providers/base.rs"));
    let registry = production_source(&source_root.join("providers/provider_registry.rs"));
    let runtime = production_source(&source_root.join("runtime.rs"));

    assert!(provider_base.contains("enum ProviderExecutionRoute"));
    assert!(provider_base.contains("NativeModel"));
    assert!(provider_base.contains("ExternalAgent"));
    assert!(provider_base.contains(
        "const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::NativeModel"
    ));
    assert!(registry.contains("execution_route: F::EXECUTION_ROUTE"));
    assert!(runtime.contains("RuntimeExecutionRoute::ExternalAgent"));
    assert!(runtime.contains("RuntimeExecutionRoute::NativeModel"));
    assert!(runtime.contains("RuntimeRepositoryRoute"));
    assert!(!runtime.contains("aws_bedrock"));
    assert!(!runtime.contains("sagemaker_tgi"));

    for removed in ["providers/gemini_cli.rs", "providers/claude_code.rs"] {
        assert!(
            !source_root.join(removed).exists(),
            "removed legacy CLI provider reappeared: {removed}"
        );
    }
    for provider_source in [
        "providers/codex_acp.rs",
        "providers/claude_acp.rs",
        "providers/copilot_acp.rs",
        "providers/amp_acp.rs",
        "providers/pi_acp.rs",
    ] {
        let source = production_source(&source_root.join(provider_source));
        assert!(
            source.contains(
                "const EXECUTION_ROUTE: ProviderExecutionRoute = ProviderExecutionRoute::ExternalAgent"
            ),
            "External Agent Provider {provider_source} does not declare its execution route"
        );
    }
}

#[test]
fn runtime_owned_names_use_the_praxis_namespace() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let owned_files = [
        "deploy/runtime/Containerfile",
        "deploy/runtime/package.json",
        "deploy/runtime/package-lock.json",
        "deploy/runtime/README.md",
        "crates/goose/src/session/repository.rs",
        "crates/goose/src/runtime.rs",
        "crates/goose/src/acp/provider.rs",
        "crates/goose/src/acp/coding_agent_authentication.rs",
        "crates/goose/src/providers/codex_acp.rs",
        "crates/goose-cli/src/cli.rs",
    ];
    let retired_names = [
        "DOMAINRY_CODE_VERSION",
        "domainry-code-runtime-agents",
        "domainry-code.db",
        "/opt/domainry-coding-agents",
        "/workspace/.domainry",
        "reserved .domainry",
        "Domainry Workspace Runtime",
        "Domainry Code login",
        "io.domainry.runtime",
        "domainry/code-runtime",
        "/home/domainry",
    ];

    for relative in owned_files {
        let path = repository.join(relative);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for retired in retired_names {
            assert!(
                !source.contains(retired),
                "Praxis-owned file {relative} contains retired name {retired}"
            );
        }
    }
}

#[test]
fn execution_evidence_exposes_only_observed_facts() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sources = [
        "crates/goose-acp-types/src/custom_requests.rs",
        "crates/goose/src/acp/server/execution_evidence.rs",
        "crates/goose/src/acp/server/custom_dispatch.rs",
        "crates/goose/src/acp/transport/praxis.rs",
    ];

    for relative in sources {
        let path = repository.join(relative);
        let source = production_source(&path);
        for retired in [
            "DeliveryEvidence",
            "delivery-evidence",
            "verification_status",
            "not_verified",
        ] {
            assert!(
                !source.contains(retired),
                "Execution evidence source {relative} contains retired delivery decision {retired}"
            );
        }
    }

    let types =
        production_source(&repository.join("crates/goose-acp-types/src/custom_requests.rs"));
    assert!(types.contains("_praxis/code/execution-evidence"));
    assert!(types.contains("GetExecutionEvidenceResponse"));

    let implementation =
        production_source(&repository.join("crates/goose/src/acp/server/execution_evidence.rs"));
    assert!(implementation.contains("praxis-code-execution-evidence-v1"));
    assert!(implementation.contains("ExecutionEvidenceRepository"));
    assert!(implementation.contains("ExecutionEvidencePullRequestObservation"));
}

#[test]
fn tool_security_failures_require_approval_without_logging_sensitive_payloads() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let security = production_source(&source_root.join("security/mod.rs"));
    let inspection = production_source(&source_root.join("tool_inspection.rs"));
    let approval = production_source(&source_root.join("agents/state_machine/tool_approval.rs"));
    assert!(!source_root.join("providers/gemini_cli.rs").exists());
    let whisper = production_source(&source_root.join("dictation/whisper.rs"));

    for forbidden in [
        "tool.call_json",
        "security.explanation =",
        "tool.request_id =",
        "sanitized_explanation",
    ] {
        assert!(
            !security.contains(forbidden),
            "security scanner logs sensitive field {forbidden}"
        );
    }

    assert!(inspection.contains("Security inspection was unavailable"));
    assert!(inspection.contains("InspectionAction::RequireApproval"));

    for source in [&inspection, &approval] {
        for forbidden in [
            "security.finding_id =",
            "tool.request_id =",
            "inspector.reason =",
        ] {
            assert!(
                !source.contains(forbidden),
                "tool approval telemetry contains sensitive field {forbidden}"
            );
        }
    }

    assert!(!whisper.contains("path = %model_path_ref.display()"));
    assert!(!whisper.contains("model_path_ref.display()"));
}

#[test]
fn provider_and_extension_boundaries_do_not_persist_untrusted_diagnostics() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let provider_error =
        production_source(&repository.join("crates/oi-kit-provider-types/src/errors.rs"));
    let provider_message = production_source(
        &repository.join("crates/oi-kit-provider-types/src/conversation/message.rs"),
    );
    let inference = production_source(&repository.join("crates/oi-kit-agent/src/inference.rs"));
    let compaction =
        production_source(&repository.join("crates/oi-kit-agent/src/compaction/mod.rs"));
    let extension = production_source(&repository.join("crates/oi-kit-agent/src/extension.rs"));
    let malware =
        production_source(&repository.join("crates/oi-kit-agent/src/mcp/malware_check.rs"));
    assert!(!repository
        .join("crates/goose/src/providers/codex.rs")
        .exists());
    let cursor = production_source(&repository.join("crates/goose/src/providers/cursor_agent.rs"));
    let gcp = production_source(&repository.join("crates/goose/src/providers/gcpvertexai.rs"));
    let acp_provider = production_source(&repository.join("crates/goose/src/acp/provider.rs"));
    let retry = production_source(&repository.join("crates/goose/src/agents/retry.rs"));

    assert!(provider_error.contains("safe_user_message"));
    assert!(provider_message.contains("err.safe_user_message()"));
    assert!(!provider_message.contains("top_up_url"));
    assert!(!provider_message.contains("Ran into this error: {err}"));
    assert!(!inference.contains("LLM provider error: {err}"));
    assert!(!compaction.contains("trying to compact: {error}"));
    assert!(extension.contains("safe_user_message"));
    assert!(!extension.contains("stderr = {stderr}"));
    assert!(!extension.contains("allows_environment_override"));
    assert!(!extension.contains("std::env::var"));
    assert!(extension.contains("let value = config.get_secret(key).map_err(|e|"));

    for required in [
        "MAX_OSV_PAGES",
        "MAX_OSV_RESPONSE_BYTES",
        "MAX_OSV_PAGE_TOKEN_BYTES",
        "npx_explicit_packages",
        "blocking unverified package",
        "Package was blocked by malware policy",
        ".no_proxy()",
        ".redirect(reqwest::redirect::Policy::none())",
        "response.bytes_stream()",
    ] {
        assert!(
            malware.contains(required),
            "MCP malware gate is missing {required}"
        );
    }
    assert!(!malware.contains("OSV_ENDPOINT"));
    assert!(!malware.contains("std::env::var"));
    for forbidden in ["failing open", "error!(%e", "debug!(name", "?args"] {
        assert!(
            !malware.contains(forbidden),
            "MCP malware gate contains unsafe diagnostic {forbidden}"
        );
    }

    for forbidden in [
        "Full prompt",
        "Prompt: {}",
        "stderr = %stderr",
        "Raw cursor-agent response",
    ] {
        assert!(
            !cursor.contains(forbidden),
            "CLI provider contains sensitive diagnostic {forbidden}"
        );
    }
    assert!(gcp.contains("organization policy; hiding models"));
    assert!(!acp_provider.contains("String::from_utf8_lossy(trimmed)"));
    assert!(!acp_provider.contains("ACP stderr: {}"));
    for forbidden in [
        "String::from_utf8_lossy(&output.stderr)",
        "Success check failed: command",
        "Executing shell command with timeout {:?}: {}",
    ] {
        assert!(
            !retry.contains(forbidden),
            "retry diagnostics contain sensitive command output {forbidden}"
        );
    }

    for relative in [
        "crates/goose/src/config/signup_openrouter/mod.rs",
        "crates/goose/src/config/signup_tetrate/mod.rs",
    ] {
        let source = fs::read_to_string(repository.join(relative)).unwrap();
        for forbidden in [
            "eprintln!(\"Code:",
            "Code verifier length",
            "Code challenge:",
            "Error response:",
            "Received code:",
        ] {
            assert!(
                !source.contains(forbidden),
                "PKCE flow {relative} contains sensitive output {forbidden}"
            );
        }
    }
}
