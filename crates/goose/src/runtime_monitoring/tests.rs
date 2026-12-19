use super::collector::RuntimeMonitoring;
use super::contract::{CapacityObservation, QueueObservation};
use super::*;

#[test]
fn descriptor_and_snapshot_publish_closed_low_cardinality_runtime_contract() {
    let monitoring = RuntimeMonitoring::new();
    monitoring.record_dependency(RuntimeDependencyKind::IdentityPrincipal, true);
    monitoring.record_dependency(RuntimeDependencyKind::LocalState, true);
    monitoring.record_operation(RuntimeSloOperation::RunLifecycle, true);
    monitoring.record_operation(RuntimeSloOperation::EventPersistence, true);
    monitoring.record_operation(RuntimeSloOperation::ApprovalResolution, true);
    monitoring.record_operation(RuntimeSloOperation::WorkspaceCommand, true);

    let descriptor_json = serde_json::to_value(monitoring.descriptor()).unwrap();
    assert_eq!(
        descriptor_json["protocol_version"],
        "domainry-monitoring-protocol-v2"
    );
    assert_eq!(
        descriptor_json["capabilities"],
        serde_json::json!(["snapshot"])
    );

    let snapshot = monitoring.snapshot(RuntimeMonitoringFacts {
        active_workspaces: 2,
        prepared_providers: 1,
        counts: WorkspaceMonitoringCounts {
            active_runs: 1,
            pending_approvals: 3,
            provider_sessions: 2,
            workspace_events: 14,
            fact_outbox_entries: 5,
            usage_outbox_entries: 2,
        },
        admission_probe: None,
        message_admission_configured: false,
    });
    let snapshot_json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        snapshot_json["contract_version"],
        "domainry-monitoring-observation-v2"
    );
    assert_eq!(snapshot_json["owners"][0]["status"], "healthy");
    assert_eq!(snapshot_json["owners"][0]["descriptor"]["owner"], "runtime");
    assert_eq!(
        snapshot_json["owners"][0]["descriptor"]["module"],
        "praxis_code"
    );
    assert_eq!(
        snapshot_json["owners"][0]["descriptor"]["schema_hash"]
            .as_str()
            .unwrap()
            .len(),
        64
    );

    let second_snapshot = monitoring.snapshot(RuntimeMonitoringFacts::default());
    let second_json = serde_json::to_value(&second_snapshot).unwrap();
    assert_eq!(
        snapshot_json["owners"][0]["descriptor"]["schema_hash"],
        second_json["owners"][0]["descriptor"]["schema_hash"]
    );

    let metrics_text = write_openmetrics(&snapshot);
    assert!(metrics_text.contains(
        "domainry_owner_status{owner=\"runtime\",module=\"praxis_code\",topology=\"runtime\"} 0"
    ));
    assert!(metrics_text
        .contains("domainry_owner_capacity_current{owner=\"runtime\",key=\"runtime.runs\"} 1"));
    assert!(metrics_text.contains(
        "domainry_owner_capacity_current{owner=\"runtime\",key=\"runtime.pending_approvals\"} 3"
    ));
    assert!(metrics_text.contains(
        "domainry_owner_capacity_current{owner=\"runtime\",key=\"runtime.provider_sessions\"} 2"
    ));
    assert!(metrics_text
        .contains("domainry_owner_queue_depth{owner=\"runtime\",key=\"runtime.fact_outbox\"} 5"));
    assert!(metrics_text
        .contains("domainry_owner_queue_depth{owner=\"runtime\",key=\"runtime.usage_outbox\"} 2"));
    assert!(metrics_text
        .contains("domainry_owner_slo_good{owner=\"runtime\",key=\"runtime.run_lifecycle\"} 1"));
}

#[test]
fn snapshot_degrades_on_required_dependency_failure_and_never_exposes_payloads() {
    let monitoring = RuntimeMonitoring::new();
    monitoring.record_dependency(RuntimeDependencyKind::IdentityPrincipal, true);
    monitoring.record_dependency(RuntimeDependencyKind::LocalState, false);
    monitoring.record_operation(RuntimeSloOperation::EventPersistence, false);

    let snapshot = monitoring.snapshot(RuntimeMonitoringFacts {
        active_workspaces: 1,
        prepared_providers: 1,
        counts: WorkspaceMonitoringCounts {
            active_runs: 1,
            pending_approvals: 1,
            provider_sessions: 1,
            workspace_events: 4,
            fact_outbox_entries: 2,
            usage_outbox_entries: 1,
        },
        admission_probe: None,
        message_admission_configured: true,
    });
    let serialized = serde_json::to_string(&snapshot).unwrap();
    let metrics = write_openmetrics(&snapshot);
    let snapshot_json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(snapshot_json["owners"][0]["status"], "unavailable");

    for forbidden in [
        "prompt",
        "tool_payload",
        "workspace_id",
        "session_id",
        "run_id",
        "secret",
        "token",
        "authorization",
    ] {
        assert!(
            !serialized.to_ascii_lowercase().contains(forbidden),
            "snapshot leaked forbidden field {forbidden}"
        );
        assert!(
            !metrics.to_ascii_lowercase().contains(forbidden),
            "metrics leaked forbidden field {forbidden}"
        );
    }

    let queues = snapshot_json["owners"][0]["queues"].as_array().unwrap();
    for queue in queues {
        assert_eq!(queue["meta"]["availability"], "unknown");
        assert_eq!(queue["state"], "unknown");
        assert!(queue.get("depth").is_none());
        assert!(queue.get("drain_eta_seconds").is_none());
        assert!(queue.get("retry_count").is_none());
        assert!(queue.get("dead_letter_count").is_none());
    }
}

#[test]
fn capacity_and_queue_observations_serialize_typed_fields_without_fabricating_unknowns() {
    let observed_at = 1_765_000_000_000_i64;
    let capacity = CapacityObservation::with_limit(
        "runtime.runs",
        "active_run",
        "runs",
        16,
        64,
        observed_at,
        "runtime_active_run_limit",
    )
    .with_observed_rates(3.0, 1.0);
    let capacity_json = serde_json::to_value(&capacity).unwrap();
    assert_eq!(capacity_json["current"], 16.0);
    assert_eq!(capacity_json["configured_limit"], 64.0);
    assert_eq!(capacity_json["effective_limit"], 64.0);
    assert_eq!(capacity_json["headroom"], 48.0);
    assert_eq!(capacity_json["arrival_rate"], 3.0);
    assert_eq!(capacity_json["completion_rate"], 1.0);
    assert_eq!(capacity_json["net_growth_rate"], 2.0);
    assert_eq!(capacity_json["exhaustion_eta_seconds"], 24.0);
    assert_eq!(
        capacity_json["threshold_profile"],
        "runtime_active_run_limit"
    );
    assert_eq!(capacity_json["meta"]["unit"], "runs");
    assert_eq!(capacity_json["meta"]["source"], "runtime_state");
    assert_eq!(capacity_json["state"], "normal");

    let capacity_without_limit = CapacityObservation::with_limit(
        "runtime.runs",
        "active_run",
        "runs",
        4,
        0,
        observed_at,
        "runtime_active_run_limit",
    )
    .with_observed_rates(3.0, 1.0);
    let without_limit_json = serde_json::to_value(&capacity_without_limit).unwrap();
    assert!(without_limit_json.get("configured_limit").is_none());
    assert!(without_limit_json.get("effective_limit").is_none());
    assert!(without_limit_json.get("headroom").is_none());
    assert!(without_limit_json.get("exhaustion_eta_seconds").is_none());

    let not_configured_capacity = CapacityObservation::not_configured(
        "runtime.runs",
        "active_run",
        "runtime_config",
        "runs",
        "runtime_active_run_limit",
    );
    let not_configured_capacity_json = serde_json::to_value(&not_configured_capacity).unwrap();
    assert_eq!(
        not_configured_capacity_json["meta"]["availability"],
        "not_configured"
    );
    assert_eq!(not_configured_capacity_json["state"], "unknown");
    assert!(not_configured_capacity_json.get("current").is_none());
    assert!(not_configured_capacity_json
        .get("configured_limit")
        .is_none());
    assert!(not_configured_capacity_json
        .get("net_growth_rate")
        .is_none());
    assert!(not_configured_capacity_json
        .get("exhaustion_eta_seconds")
        .is_none());

    let queue = QueueObservation::from_depth("runtime.fact_outbox", 20, 4_096, 0, observed_at)
        .with_observed_flow(Some(45.0), 1.0, 5.0, Some("runtime.runs"), Some(3), Some(1));
    let queue_json = serde_json::to_value(&queue).unwrap();
    assert_eq!(queue_json["depth"], 20.0);
    assert_eq!(queue_json["oldest_age_seconds"], 45.0);
    assert_eq!(queue_json["arrival_rate"], 1.0);
    assert_eq!(queue_json["completion_rate"], 5.0);
    assert_eq!(queue_json["drain_eta_seconds"], 5.0);
    assert_eq!(queue_json["capacity_key"], "runtime.runs");
    assert_eq!(queue_json["retry_count"], 3);
    assert_eq!(queue_json["dead_letter_count"], 1);
    assert_eq!(queue_json["state"], "converging");

    let not_configured_queue =
        QueueObservation::not_configured("runtime.fact_outbox", "runtime_config", "entries");
    let not_configured_queue_json = serde_json::to_value(&not_configured_queue).unwrap();
    assert_eq!(
        not_configured_queue_json["meta"]["availability"],
        "not_configured"
    );
    assert_eq!(not_configured_queue_json["state"], "unknown");
    assert!(not_configured_queue_json.get("depth").is_none());
    assert!(not_configured_queue_json
        .get("oldest_age_seconds")
        .is_none());
    assert!(not_configured_queue_json.get("arrival_rate").is_none());
    assert!(not_configured_queue_json.get("completion_rate").is_none());
    assert!(not_configured_queue_json.get("drain_eta_seconds").is_none());
    assert!(not_configured_queue_json.get("capacity_key").is_none());
    assert!(not_configured_queue_json.get("retry_count").is_none());
    assert!(not_configured_queue_json.get("dead_letter_count").is_none());
}

#[test]
fn verifier_probe_fills_idle_window_without_masking_failed_admission() {
    let monitoring = RuntimeMonitoring::new();
    let mut facts = RuntimeMonitoringFacts {
        message_admission_configured: true,
        admission_probe: Some(true),
        ..Default::default()
    };
    let state = |facts| {
        serde_json::to_value(monitoring.snapshot(facts)).unwrap()["owners"][0]["dependencies"][2]
            ["state"]
            .clone()
    };
    assert_eq!(state(facts), "available");
    monitoring.record_dependency(RuntimeDependencyKind::MessageAdmission, false);
    assert_eq!(state(facts), "unavailable");
    monitoring.record_dependency(RuntimeDependencyKind::MessageAdmission, true);
    facts.admission_probe = Some(false);
    assert_eq!(state(facts), "unavailable");
}
