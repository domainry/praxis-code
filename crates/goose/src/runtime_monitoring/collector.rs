use super::contract::{
    derive_owner_status, format_timestamp, owner_descriptor, CapacityObservation,
    DependencyObservation, DependencyState, Identity, ObservationEnvelope, OwnerObservation,
    ProtocolDescriptor, QueueObservation, SignalMeta, SloInput, CAPACITY_KEYS, CONTRACT_VERSION,
    DEPENDENCY_FRESHNESS_MILLIS, DEPENDENCY_KEYS, MODULE, PROTOCOL_VERSION, QUEUE_KEYS, SLO_KEYS,
    WINDOW_MILLIS, WINDOW_SECONDS,
};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_EVENTS: usize = 8_192;
const WORKSPACE_CAPACITY_LIMIT: u64 = 64;
const RUN_CAPACITY_LIMIT: u64 = 64;
const PROVIDER_SESSION_CAPACITY_LIMIT: u64 = 64;
const PENDING_APPROVAL_CAPACITY_LIMIT: u64 = 256;
const FACT_OUTBOX_QUEUE_LIMIT: u64 = 4_096;
const USAGE_OUTBOX_QUEUE_LIMIT: u64 = 4_096;
const WORKSPACE_EVENT_QUEUE_LIMIT: u64 = 65_536;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeSloOperation {
    RunLifecycle,
    EventPersistence,
    ApprovalResolution,
    WorkspaceCommand,
}

impl RuntimeSloOperation {
    const fn key(self) -> &'static str {
        match self {
            Self::RunLifecycle => "runtime.run_lifecycle",
            Self::EventPersistence => "runtime.event_persistence",
            Self::ApprovalResolution => "runtime.approval_resolution",
            Self::WorkspaceCommand => "runtime.workspace_command",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeDependencyKind {
    IdentityPrincipal,
    LocalState,
    MessageAdmission,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct WorkspaceMonitoringCounts {
    pub(crate) active_runs: u64,
    pub(crate) pending_approvals: u64,
    pub(crate) provider_sessions: u64,
    pub(crate) workspace_events: u64,
    pub(crate) fact_outbox_entries: u64,
    pub(crate) usage_outbox_entries: u64,
}

impl WorkspaceMonitoringCounts {
    pub(crate) fn merge(&mut self, other: Self) {
        self.active_runs = self.active_runs.saturating_add(other.active_runs);
        self.pending_approvals = self
            .pending_approvals
            .saturating_add(other.pending_approvals);
        self.provider_sessions = self
            .provider_sessions
            .saturating_add(other.provider_sessions);
        self.workspace_events = self.workspace_events.saturating_add(other.workspace_events);
        self.fact_outbox_entries = self
            .fact_outbox_entries
            .saturating_add(other.fact_outbox_entries);
        self.usage_outbox_entries = self
            .usage_outbox_entries
            .saturating_add(other.usage_outbox_entries);
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RuntimeMonitoringFacts {
    pub(crate) active_workspaces: u64,
    pub(crate) prepared_providers: u64,
    pub(crate) counts: WorkspaceMonitoringCounts,
    pub(crate) message_admission_configured: bool,
    pub(crate) admission_probe: Option<bool>,
}

#[derive(Clone, Copy)]
struct OperationEvent {
    observed_at: i64,
    operation: RuntimeSloOperation,
    succeeded: bool,
}

#[derive(Clone, Copy, Default)]
struct DependencyRecord {
    observed_at: Option<i64>,
    healthy: bool,
}

#[derive(Default)]
struct MonitoringState {
    identity_principal: DependencyRecord,
    local_state: DependencyRecord,
    message_admission: DependencyRecord,
    events: VecDeque<OperationEvent>,
}

pub(crate) struct RuntimeMonitoring {
    state: Mutex<MonitoringState>,
}

static GLOBAL_MONITORING: OnceLock<RuntimeMonitoring> = OnceLock::new();

pub(crate) fn global_monitoring() -> &'static RuntimeMonitoring {
    GLOBAL_MONITORING.get_or_init(RuntimeMonitoring::new)
}

impl RuntimeMonitoring {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(MonitoringState::default()),
        }
    }

    pub(crate) fn record_operation(&self, operation: RuntimeSloOperation, succeeded: bool) {
        let observed_at = now_millis();
        let mut state = self.lock_state();
        retain_window(&mut state.events, observed_at);
        if state.events.len() == MAX_EVENTS {
            state.events.pop_front();
        }
        state.events.push_back(OperationEvent {
            observed_at,
            operation,
            succeeded,
        });
    }

    pub(crate) fn record_dependency(&self, kind: RuntimeDependencyKind, healthy: bool) {
        let record = DependencyRecord {
            observed_at: Some(now_millis()),
            healthy,
        };
        let mut state = self.lock_state();
        match kind {
            RuntimeDependencyKind::IdentityPrincipal => state.identity_principal = record,
            RuntimeDependencyKind::LocalState => state.local_state = record,
            RuntimeDependencyKind::MessageAdmission => state.message_admission = record,
        }
    }

    pub(crate) fn descriptor(&self) -> ProtocolDescriptor {
        ProtocolDescriptor {
            protocol_version: PROTOCOL_VERSION,
            mode: "runtime",
            capabilities: ["snapshot"],
        }
    }

    pub(crate) fn snapshot(&self, facts: RuntimeMonitoringFacts) -> ObservationEnvelope {
        let observed_at = now_millis();
        let (identity_principal, local_state, message_admission, events) = {
            let mut state = self.lock_state();
            retain_window(&mut state.events, observed_at);
            (
                state.identity_principal,
                state.local_state,
                state.message_admission,
                state.events.clone(),
            )
        };
        let local_state_unavailable = local_state.observed_at.is_some() && !local_state.healthy;
        let provider_sessions = facts.counts.provider_sessions.max(facts.prepared_providers);
        let capacities = [
            if local_state_unavailable {
                CapacityObservation::unknown(
                    CAPACITY_KEYS[0],
                    "pending_approval",
                    "runtime_local_state",
                    "approvals",
                    "local_state_unavailable",
                    "runtime_pending_approval_limit",
                )
            } else {
                CapacityObservation::with_limit(
                    CAPACITY_KEYS[0],
                    "pending_approval",
                    "approvals",
                    facts.counts.pending_approvals,
                    PENDING_APPROVAL_CAPACITY_LIMIT,
                    observed_at,
                    "runtime_pending_approval_limit",
                )
            },
            CapacityObservation::with_limit(
                CAPACITY_KEYS[1],
                "provider_session",
                "sessions",
                provider_sessions,
                PROVIDER_SESSION_CAPACITY_LIMIT,
                observed_at,
                "runtime_provider_session_limit",
            ),
            if local_state_unavailable {
                CapacityObservation::unknown(
                    CAPACITY_KEYS[2],
                    "active_run",
                    "runtime_local_state",
                    "runs",
                    "local_state_unavailable",
                    "runtime_active_run_limit",
                )
            } else {
                CapacityObservation::with_limit(
                    CAPACITY_KEYS[2],
                    "active_run",
                    "runs",
                    facts.counts.active_runs,
                    RUN_CAPACITY_LIMIT,
                    observed_at,
                    "runtime_active_run_limit",
                )
            },
            CapacityObservation::with_limit(
                CAPACITY_KEYS[3],
                "workspace",
                "workspaces",
                facts.active_workspaces,
                WORKSPACE_CAPACITY_LIMIT,
                observed_at,
                "runtime_workspace_limit",
            ),
        ];

        let event_failures = count_failures(&events, RuntimeSloOperation::EventPersistence);
        let queues = if local_state_unavailable {
            [
                QueueObservation::unknown(
                    QUEUE_KEYS[0],
                    "runtime_local_state",
                    "entries",
                    "local_state_unavailable",
                ),
                QueueObservation::unknown(
                    QUEUE_KEYS[1],
                    "runtime_local_state",
                    "entries",
                    "local_state_unavailable",
                ),
                QueueObservation::unknown(
                    QUEUE_KEYS[2],
                    "runtime_local_state",
                    "entries",
                    "local_state_unavailable",
                ),
            ]
        } else {
            [
                QueueObservation::from_depth(
                    QUEUE_KEYS[0],
                    facts.counts.fact_outbox_entries,
                    FACT_OUTBOX_QUEUE_LIMIT,
                    event_failures,
                    observed_at,
                ),
                QueueObservation::from_depth(
                    QUEUE_KEYS[1],
                    facts.counts.usage_outbox_entries,
                    USAGE_OUTBOX_QUEUE_LIMIT,
                    event_failures,
                    observed_at,
                ),
                QueueObservation::from_depth(
                    QUEUE_KEYS[2],
                    facts.counts.workspace_events,
                    WORKSPACE_EVENT_QUEUE_LIMIT,
                    event_failures,
                    observed_at,
                ),
            ]
        };

        let mut admission_source = "runtime_message_admission";
        let mut message_admission = message_admission;
        if let Some(healthy) = facts.admission_probe {
            let idle = message_admission
                .observed_at
                .is_none_or(|at| observed_at.saturating_sub(at) > DEPENDENCY_FRESHNESS_MILLIS);
            if idle || !healthy {
                admission_source = "runtime_admission_verifier_probe";
                message_admission = DependencyRecord {
                    observed_at: Some(observed_at),
                    healthy,
                };
            }
        }
        let dependencies = [
            dependency_observation(
                DEPENDENCY_KEYS[0],
                "identity_principal",
                true,
                "runtime_identity_principal",
                identity_principal,
                observed_at,
            ),
            dependency_observation(
                DEPENDENCY_KEYS[1],
                "local_state_store",
                true,
                "runtime_local_state",
                local_state,
                observed_at,
            ),
            dependency_observation(
                DEPENDENCY_KEYS[2],
                "message_admission",
                facts.message_admission_configured,
                admission_source,
                message_admission,
                observed_at,
            ),
        ];

        let slo_inputs = SLO_KEYS.map(|key| slo_observation(key, &events, observed_at));
        let status = derive_owner_status(&capacities, &queues, &dependencies, &slo_inputs);
        let timestamp = format_timestamp(observed_at);

        ObservationEnvelope {
            contract_version: CONTRACT_VERSION,
            observed_at: timestamp.clone(),
            runtime_id: "praxis_code_runtime",
            identity: Identity {
                service_name: MODULE,
                service_version: env!("CARGO_PKG_VERSION"),
            },
            owners: [OwnerObservation {
                descriptor: owner_descriptor(),
                observed_at: timestamp,
                status,
                capacities,
                queues,
                dependencies,
                slo_inputs,
                controls: [],
            }],
            collection_errors: [],
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MonitoringState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn dependency_observation(
    key: &'static str,
    kind: &'static str,
    required: bool,
    source: &'static str,
    record: DependencyRecord,
    now: i64,
) -> DependencyObservation {
    let Some(observed_at) = record.observed_at else {
        if !required {
            return DependencyObservation::new(
                key,
                kind,
                false,
                SignalMeta::not_configured(source, "attempts"),
                DependencyState::NotConfigured,
                None,
            );
        }
        return DependencyObservation::new(
            key,
            kind,
            required,
            SignalMeta::unknown(source, "attempts", "dependency_not_observed"),
            DependencyState::Unknown,
            None,
        );
    };
    if now.saturating_sub(observed_at) > DEPENDENCY_FRESHNESS_MILLIS {
        return DependencyObservation::new(
            key,
            kind,
            required,
            SignalMeta::stale(observed_at, source, "attempts"),
            DependencyState::Degraded,
            Some(if record.healthy { 0.0 } else { 1.0 }),
        );
    }
    DependencyObservation::new(
        key,
        kind,
        required,
        SignalMeta::available(observed_at, source, "attempts", 0),
        if record.healthy {
            DependencyState::Available
        } else {
            DependencyState::Unavailable
        },
        Some(if record.healthy { 0.0 } else { 1.0 }),
    )
}

fn slo_observation(
    key: &'static str,
    events: &VecDeque<OperationEvent>,
    observed_at: i64,
) -> SloInput {
    let operation = match key {
        "runtime.approval_resolution" => RuntimeSloOperation::ApprovalResolution,
        "runtime.event_persistence" => RuntimeSloOperation::EventPersistence,
        "runtime.run_lifecycle" => RuntimeSloOperation::RunLifecycle,
        "runtime.workspace_command" => RuntimeSloOperation::WorkspaceCommand,
        _ => unreachable!("Runtime SLO keys are closed"),
    };
    let mut good = 0_u64;
    let mut bad = 0_u64;
    for event in events {
        if event.operation == operation {
            if event.succeeded {
                good += 1;
            } else {
                bad += 1;
            }
        }
    }
    SloInput::new(
        operation.key(),
        SignalMeta::available(
            observed_at,
            "runtime_operation_recorder",
            "attempts",
            WINDOW_SECONDS,
        ),
        0.99,
        good,
        bad,
    )
}

fn count_failures(events: &VecDeque<OperationEvent>, operation: RuntimeSloOperation) -> u64 {
    events
        .iter()
        .filter(|event| event.operation == operation && !event.succeeded)
        .count() as u64
}

fn retain_window(events: &mut VecDeque<OperationEvent>, now: i64) {
    let cutoff = now.saturating_sub(WINDOW_MILLIS);
    while events
        .front()
        .is_some_and(|event| event.observed_at < cutoff)
    {
        events.pop_front();
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}
