use std::fs;
use std::path::{Path, PathBuf};

fn production_source(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
        .split("#[cfg(test)]")
        .next()
        .unwrap()
        .to_string()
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
        if path.file_name().is_some_and(|name| name == "tests.rs") {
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

    for provider_source in [
        "providers/codex_acp.rs",
        "providers/claude_acp.rs",
        "providers/copilot_acp.rs",
        "providers/amp_acp.rs",
        "providers/pi_acp.rs",
        "providers/gemini_cli.rs",
        "providers/claude_code.rs",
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
        "praxis-code-runtime-agents",
        "praxis-code.db",
        "/opt/praxis-coding-agents",
        "/workspace/.praxis",
        "reserved .praxis",
        "Praxis Workspace Runtime",
        "Praxis Code login",
        "io.praxis.runtime",
        "praxis/code-runtime",
        "/home/praxis",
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
