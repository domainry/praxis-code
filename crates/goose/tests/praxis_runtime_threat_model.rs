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
