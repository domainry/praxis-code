use std::fs;
use std::path::Path;

#[test]
fn compromised_runtime_threat_model_is_source_owned_and_fail_closed() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let threat_model =
        fs::read_to_string(manifest.join("../../docs/praxis-runtime-threat-model.md")).unwrap();

    for required in [
        "The Runtime is assumed completely compromised",
        "Prompt instructions, an LLM Guard",
        "are not credential or tenant-isolation boundaries",
        "platform-shared LLM",
        "Kubernetes ServiceAccount credentials",
        "Docker/containerd sockets",
        "default-deny egress",
        "trusted Runtime Principal",
        "fail closed",
        "S0-002 through S0-019 remain open",
    ] {
        assert!(
            threat_model.contains(required),
            "Runtime threat model is missing invariant: {required}"
        );
    }
}

#[test]
fn runtime_startup_enforces_its_in_process_part_of_the_threat_model() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime = fs::read_to_string(manifest.join("src/runtime.rs")).unwrap();
    let containerfile =
        fs::read_to_string(manifest.join("../../deploy/runtime/Containerfile")).unwrap();

    for required in [
        "validate_runtime_environment(std::env::vars_os())?",
        "validate_runtime_credential_mounts()?",
        "FORBIDDEN_RUNTIME_CREDENTIAL_MOUNTS",
        "RuntimeRepositoryRoute",
        "RuntimeGitProxy::start",
        "is_runtime_git_proxy_origin",
    ] {
        assert!(
            runtime.contains(required),
            "Runtime startup is missing threat-model enforcement: {required}"
        );
    }
    for forbidden in [
        "ConversationGuard",
        "RuntimeUsage",
        "CodeEventClient",
        "SecretClient",
    ] {
        assert!(
            !runtime.contains(forbidden),
            "Runtime composition reintroduced platform client {forbidden}"
        );
    }
    assert!(containerfile.contains("USER 10001:10001"));
}

#[test]
fn runtime_git_proxy_never_reflects_broker_error_bodies_or_headers() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let proxy = fs::read_to_string(manifest.join("src/runtime_git.rs")).unwrap();

    for required in [
        "status != StatusCode::OK",
        "has_exact_content_type(upstream.headers(), response_content_type)",
        "low_sensitivity_error(StatusCode::BAD_GATEWAY)",
        ".header(header::CACHE_CONTROL, \"no-store\")",
        ".header(header::CONTENT_TYPE, response_content_type)",
    ] {
        assert!(
            proxy.contains(required),
            "Runtime Git proxy is missing response boundary {required}"
        );
    }
    for forbidden in [
        "Response::builder().status(status)",
        "upstream.headers().get(name.as_str())",
    ] {
        assert!(
            !proxy.contains(forbidden),
            "Runtime Git proxy reflects Broker response metadata through {forbidden}"
        );
    }
}

#[test]
fn runtime_git_remote_url_never_contains_a_bearer_credential() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let proxy = fs::read_to_string(manifest.join("src/runtime_git.rs")).unwrap();

    assert!(proxy.contains("origin: format!(\"http://{address}/repository.git\")"));
    for forbidden in [
        "route_token",
        "/{token}/repository.git",
        "{route_token}/repository.git",
    ] {
        assert!(
            !proxy.contains(forbidden),
            "Runtime Git persisted a credential-bearing remote through {forbidden}"
        );
    }
}

#[test]
fn provider_observability_never_logs_model_payloads_or_raw_error_details() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let toolshim = fs::read_to_string(manifest.join("src/providers/toolshim.rs")).unwrap();
    let retry = fs::read_to_string(manifest.join("../oi-kit-provider-types/src/retry.rs")).unwrap();
    let errors =
        fs::read_to_string(manifest.join("../oi-kit-provider-types/src/errors.rs")).unwrap();

    for forbidden in ["Tool interpreter payload", "Tool interpreter response"] {
        assert!(
            !toolshim.contains(forbidden),
            "Tool Shim reintroduced model payload logging through {forbidden}"
        );
    }
    for required in [
        "error_type = error.telemetry_type()",
        "error_type = refresh_err.telemetry_type()",
    ] {
        assert!(
            retry.contains(required),
            "Provider retry logging is missing redacted field {required}"
        );
    }
    for forbidden in ["retrying ({}/{}): {:?}", "auth error, retrying: {:?}"] {
        assert!(
            !retry.contains(forbidden),
            "Provider retry logging reintroduced raw error formatting through {forbidden}"
        );
    }
    assert!(errors.contains("impl fmt::Debug for ProviderError"));
    assert!(!errors.contains("derive(Error, Debug"));
}

#[test]
fn managed_runtime_never_persists_or_exports_full_llm_diagnostics() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = fs::read_to_string(manifest.join("../goose-cli/src/main.rs")).unwrap();
    let logging = fs::read_to_string(manifest.join("../goose-cli/src/logging.rs")).unwrap();
    let diagnostics = fs::read_to_string(manifest.join("src/acp/server/diagnostics.rs")).unwrap();

    assert!(main.contains("request_logs_enabled_for_invocation(std::env::args_os())"));
    assert!(logging.contains("if enable_request_log"));
    assert!(logging.contains("command.as_ref() == OsStr::new(\"runtime\")"));
    assert!(diagnostics.contains("(GoosePlatform::PraxisRuntime, DiagnosticsReportLevel::Full)"));
    assert!(diagnostics.contains("Full diagnostics are unavailable in Praxis Runtime"));
}

#[test]
fn runtime_telemetry_has_no_content_capture_or_raw_correlation_identifiers() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = [
        "src/agents/gen_ai_telemetry.rs",
        "src/agents/reply_parts.rs",
        "src/agents/services.rs",
        "src/agents/state_machine/ops_toolcalling.rs",
        "src/agents/state_machine/session.rs",
        "../oi-kit-agent/src/final_output.rs",
        "../oi-kit-agent/src/inference.rs",
    ];
    let forbidden = [
        "OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT",
        "gen_ai.input.messages",
        "gen_ai.output.messages",
        "gen_ai.tool.call.arguments",
        "gen_ai.tool.call.result",
        "gen_ai.conversation.id",
        "gen_ai.tool.call.id",
        "gen_ai.response.id",
        "gen_ai.request.id",
        "gen_ai.provider.name",
        "gen_ai.request.model",
        "gen_ai.response.model",
        "gen_ai.response.finish_reasons",
        "gen_ai.tool.name",
    ];

    for path in sources {
        let source = fs::read_to_string(manifest.join(path)).unwrap();
        let production = source.split("#[cfg(test)]").next().unwrap_or(&source);
        for field in forbidden {
            assert!(
                !production.contains(field),
                "Runtime telemetry source {path} reintroduced sensitive field {field}"
            );
        }
    }

    let otlp = fs::read_to_string(manifest.join("src/otel/otlp.rs")).unwrap();
    let production = otlp.split("#[cfg(test)]").next().unwrap_or(&otlp);
    for forbidden in [
        "with_tracing_span_attributes",
        "KeyValue::new(\"host.name\"",
        "KeyValue::new(\"user.name\"",
    ] {
        assert!(
            !production.contains(forbidden),
            "OTLP export reintroduced host, user, or span business identifiers through {forbidden}"
        );
    }

    let main = fs::read_to_string(manifest.join("../goose-cli/src/main.rs")).unwrap();
    let cli_manifest = fs::read_to_string(manifest.join("../goose-cli/Cargo.toml")).unwrap();
    let logging = fs::read_to_string(manifest.join("src/logging.rs")).unwrap();
    let runtime = fs::read_to_string(manifest.join("src/runtime.rs")).unwrap();
    assert!(main.contains("is_managed_runtime_invocation(std::env::args_os())"));
    assert!(main.contains("install_managed_runtime_panic_hook()"));
    assert!(main.contains("Praxis Runtime terminated unexpectedly"));
    assert!(cli_manifest
        .contains("praxis-runtime = [\"acp-http\", \"otel\", \"dep:praxis-llm-guard-admission\"]"));
    assert!(logging.contains("if !config.managed_runtime"));
    assert!(production.contains("create_managed_runtime_tracing_filter"));
    assert!(production.contains("if !managed_runtime"));
    assert!(production.contains("managed_runtime_otel_environment_safe()"));
    assert!(production.contains("create_resource_for_profile(managed_runtime)"));
    assert!(runtime.contains("allowed_runtime_otel_environment(&key, &value)"));
    assert!(runtime.contains("key.starts_with(\"OTEL_EXPORTER_OTLP\")"));
    assert!(runtime.contains("OTEL_RESOURCE_ATTRIBUTES"));
    assert!(!runtime.contains("runtime_id = %runtime_id.0"));

    let gateway = fs::read_to_string(manifest.join("src/runtime_gateway.rs")).unwrap();
    assert!(gateway.contains("RuntimeGatewayPrincipal([REDACTED])"));
    assert!(!gateway.contains(".field(\"runtime_id\", &self.access.runtime_id)"));
}
