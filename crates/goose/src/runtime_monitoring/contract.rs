use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(super) const CONTRACT_VERSION: &str = "domainry-monitoring-observation-v2";
pub(super) const PROTOCOL_VERSION: &str = "domainry-monitoring-protocol-v2";
pub(super) const OWNER: &str = "runtime";
pub(super) const MODULE: &str = "praxis_code";
pub(super) const TOPOLOGY: &str = "runtime";
pub(super) const WINDOW_MILLIS: i64 = 5 * 60 * 1_000;
pub(super) const WINDOW_SECONDS: i64 = WINDOW_MILLIS / 1_000;
pub(super) const DEPENDENCY_FRESHNESS_MILLIS: i64 = 90 * 1_000;

pub(super) const CAPACITY_KEYS: [&str; 4] = [
    "runtime.pending_approvals",
    "runtime.provider_sessions",
    "runtime.runs",
    "runtime.workspaces",
];
pub(super) const QUEUE_KEYS: [&str; 3] = [
    "runtime.fact_outbox",
    "runtime.usage_outbox",
    "runtime.workspace_events",
];
pub(super) const DEPENDENCY_KEYS: [&str; 3] = [
    "runtime.identity_principal",
    "runtime.local_state",
    "runtime.message_admission",
];
pub(super) const SLO_KEYS: [&str; 4] = [
    "runtime.approval_resolution",
    "runtime.event_persistence",
    "runtime.run_lifecycle",
    "runtime.workspace_command",
];

#[derive(Serialize)]
pub(crate) struct ProtocolDescriptor {
    pub(super) protocol_version: &'static str,
    pub(super) mode: &'static str,
    pub(super) capabilities: [&'static str; 1],
}

#[derive(Clone, Serialize)]
pub(super) struct OwnerDescriptor {
    contract_version: &'static str,
    schema_hash: String,
    owner: &'static str,
    module: &'static str,
    service: &'static str,
    topology: &'static str,
    freshness_seconds: i64,
    capacity_keys: [&'static str; 4],
    queue_keys: [&'static str; 3],
    dependency_keys: [&'static str; 3],
    slo_keys: [&'static str; 4],
    control_keys: [&'static str; 0],
}

#[derive(Serialize)]
struct DescriptorSchema<'a> {
    contract_version: &'static str,
    owner: &'static str,
    module: &'static str,
    service: &'static str,
    topology: &'static str,
    freshness_seconds: i64,
    capacity_keys: &'a [&'static str; 4],
    queue_keys: &'a [&'static str; 3],
    dependency_keys: &'a [&'static str; 3],
    slo_keys: &'a [&'static str; 4],
    control_keys: &'a [&'static str; 0],
}

pub(super) fn owner_descriptor() -> OwnerDescriptor {
    let mut descriptor = OwnerDescriptor {
        contract_version: CONTRACT_VERSION,
        schema_hash: String::new(),
        owner: OWNER,
        module: MODULE,
        service: MODULE,
        topology: TOPOLOGY,
        freshness_seconds: 30,
        capacity_keys: CAPACITY_KEYS,
        queue_keys: QUEUE_KEYS,
        dependency_keys: DEPENDENCY_KEYS,
        slo_keys: SLO_KEYS,
        control_keys: [],
    };
    let payload = serde_json::to_vec(&DescriptorSchema {
        contract_version: descriptor.contract_version,
        owner: descriptor.owner,
        module: descriptor.module,
        service: descriptor.service,
        topology: descriptor.topology,
        freshness_seconds: descriptor.freshness_seconds,
        capacity_keys: &descriptor.capacity_keys,
        queue_keys: &descriptor.queue_keys,
        dependency_keys: &descriptor.dependency_keys,
        slo_keys: &descriptor.slo_keys,
        control_keys: &descriptor.control_keys,
    })
    .expect("Runtime monitoring descriptor is serializable");
    let digest = Sha256::digest(payload);
    descriptor.schema_hash = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    descriptor
}

#[derive(Serialize)]
pub(crate) struct ObservationEnvelope {
    pub(super) contract_version: &'static str,
    pub(super) observed_at: String,
    pub(super) runtime_id: &'static str,
    pub(super) identity: Identity,
    pub(super) owners: [OwnerObservation; 1],
    pub(super) collection_errors: [CollectionError; 0],
}

#[derive(Serialize)]
pub(super) struct Identity {
    pub(super) service_name: &'static str,
    pub(super) service_version: &'static str,
}

#[derive(Serialize)]
pub(super) struct CollectionError {
    owner: &'static str,
    code: &'static str,
}

#[derive(Serialize)]
pub(super) struct OwnerObservation {
    pub(super) descriptor: OwnerDescriptor,
    pub(super) observed_at: String,
    pub(super) status: OwnerStatus,
    pub(super) capacities: [CapacityObservation; 4],
    pub(super) queues: [QueueObservation; 3],
    pub(super) dependencies: [DependencyObservation; 3],
    pub(super) slo_inputs: [SloInput; 4],
    pub(super) controls: [ControlDescriptor; 0],
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum OwnerStatus {
    Healthy,
    Degraded,
    Unavailable,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum Availability {
    Available,
    Unknown,
    Stale,
    NotConfigured,
}

#[derive(Serialize)]
pub(super) struct SignalMeta {
    pub(super) availability: Availability,
    known: bool,
    stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_at: Option<String>,
    source: &'static str,
    unit: &'static str,
    #[serde(skip_serializing_if = "is_zero")]
    window_seconds: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<&'static str>,
}

impl SignalMeta {
    pub(super) fn available(
        observed_at: i64,
        source: &'static str,
        unit: &'static str,
        window_seconds: i64,
    ) -> Self {
        Self {
            availability: Availability::Available,
            known: true,
            stale: false,
            observed_at: Some(format_timestamp(observed_at)),
            source,
            unit,
            window_seconds,
            error_code: None,
        }
    }

    pub(super) fn stale(observed_at: i64, source: &'static str, unit: &'static str) -> Self {
        Self {
            availability: Availability::Stale,
            known: true,
            stale: true,
            observed_at: Some(format_timestamp(observed_at)),
            source,
            unit,
            window_seconds: 0,
            error_code: None,
        }
    }

    pub(super) const fn unknown(
        source: &'static str,
        unit: &'static str,
        error_code: &'static str,
    ) -> Self {
        Self {
            availability: Availability::Unknown,
            known: false,
            stale: false,
            observed_at: None,
            source,
            unit,
            window_seconds: 0,
            error_code: Some(error_code),
        }
    }

    pub(super) const fn not_configured(source: &'static str, unit: &'static str) -> Self {
        Self {
            availability: Availability::NotConfigured,
            known: false,
            stale: false,
            observed_at: None,
            source,
            unit,
            window_seconds: 0,
            error_code: None,
        }
    }
}

#[derive(Serialize)]
pub(super) struct CapacityObservation {
    pub(super) key: &'static str,
    owner: &'static str,
    resource_kind: &'static str,
    pub(super) meta: SignalMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) current: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) configured_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) effective_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reserved: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) headroom: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) utilization_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) arrival_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) completion_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) net_growth_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) drain_eta_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) exhaustion_eta_seconds: Option<f64>,
    pub(super) state: CapacityState,
    threshold_profile: &'static str,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum CapacityState {
    Normal,
    Warning,
    Critical,
    Exhausted,
    Unknown,
}

impl CapacityObservation {
    pub(super) fn with_limit(
        key: &'static str,
        resource_kind: &'static str,
        unit: &'static str,
        current: u64,
        limit: u64,
        observed_at: i64,
        threshold_profile: &'static str,
    ) -> Self {
        let current_f = current as f64;
        if limit == 0 {
            return Self {
                key,
                owner: OWNER,
                resource_kind,
                meta: SignalMeta::available(observed_at, "runtime_state", unit, 0),
                current: Some(current_f),
                configured_limit: None,
                effective_limit: None,
                reserved: None,
                headroom: None,
                utilization_ratio: None,
                arrival_rate: None,
                completion_rate: None,
                net_growth_rate: None,
                drain_eta_seconds: None,
                exhaustion_eta_seconds: None,
                state: CapacityState::Normal,
                threshold_profile,
            };
        }
        let limit_f = limit as f64;
        let ratio = Some(current_f / limit_f);
        let state = match ratio {
            _ if current >= limit => CapacityState::Exhausted,
            Some(value) if value >= 0.9 => CapacityState::Critical,
            Some(value) if value >= 0.8 => CapacityState::Warning,
            _ => CapacityState::Normal,
        };
        Self {
            key,
            owner: OWNER,
            resource_kind,
            meta: SignalMeta::available(observed_at, "runtime_state", unit, 0),
            current: Some(current_f),
            configured_limit: Some(limit_f),
            effective_limit: Some(limit_f),
            reserved: None,
            headroom: Some((limit_f - current_f).max(0.0)),
            utilization_ratio: ratio,
            arrival_rate: None,
            completion_rate: None,
            net_growth_rate: None,
            drain_eta_seconds: None,
            exhaustion_eta_seconds: None,
            state,
            threshold_profile,
        }
    }

    pub(super) const fn unknown(
        key: &'static str,
        resource_kind: &'static str,
        source: &'static str,
        unit: &'static str,
        error_code: &'static str,
        threshold_profile: &'static str,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            resource_kind,
            meta: SignalMeta::unknown(source, unit, error_code),
            current: None,
            configured_limit: None,
            effective_limit: None,
            reserved: None,
            headroom: None,
            utilization_ratio: None,
            arrival_rate: None,
            completion_rate: None,
            net_growth_rate: None,
            drain_eta_seconds: None,
            exhaustion_eta_seconds: None,
            state: CapacityState::Unknown,
            threshold_profile,
        }
    }

    #[cfg(test)]
    pub(super) const fn not_configured(
        key: &'static str,
        resource_kind: &'static str,
        source: &'static str,
        unit: &'static str,
        threshold_profile: &'static str,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            resource_kind,
            meta: SignalMeta::not_configured(source, unit),
            current: None,
            configured_limit: None,
            effective_limit: None,
            reserved: None,
            headroom: None,
            utilization_ratio: None,
            arrival_rate: None,
            completion_rate: None,
            net_growth_rate: None,
            drain_eta_seconds: None,
            exhaustion_eta_seconds: None,
            state: CapacityState::Unknown,
            threshold_profile,
        }
    }

    #[cfg(test)]
    pub(super) fn with_observed_rates(mut self, arrival_rate: f64, completion_rate: f64) -> Self {
        if !self.meta.known
            || !arrival_rate.is_finite()
            || !completion_rate.is_finite()
            || arrival_rate < 0.0
            || completion_rate < 0.0
        {
            return self;
        }
        let net_growth = arrival_rate - completion_rate;
        self.arrival_rate = Some(arrival_rate);
        self.completion_rate = Some(completion_rate);
        self.net_growth_rate = Some(net_growth);
        self.exhaustion_eta_seconds = if net_growth > 0.0 {
            self.headroom.map(|headroom| headroom / net_growth)
        } else {
            None
        };
        self
    }
}

#[derive(Serialize)]
pub(super) struct QueueObservation {
    pub(super) key: &'static str,
    owner: &'static str,
    pub(super) meta: SignalMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) depth: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) oldest_age_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) arrival_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) completion_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) drain_eta_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) capacity_key: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) retry_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) dead_letter_count: Option<u64>,
    pub(super) state: QueueState,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum QueueState {
    Converging,
    Stable,
    Growing,
    NotConverging,
    Unknown,
}

impl QueueObservation {
    pub(super) fn from_depth(
        key: &'static str,
        depth: u64,
        limit: u64,
        failures_in_window: u64,
        observed_at: i64,
    ) -> Self {
        let state = if failures_in_window > 0 && depth > 0 {
            QueueState::NotConverging
        } else if depth == 0 {
            QueueState::Stable
        } else if limit > 0 && depth.saturating_mul(10) >= limit.saturating_mul(8) {
            QueueState::Growing
        } else {
            QueueState::Converging
        };
        Self {
            key,
            owner: OWNER,
            meta: SignalMeta::available(
                observed_at,
                "runtime_local_state",
                "entries",
                WINDOW_SECONDS,
            ),
            depth: Some(depth as f64),
            oldest_age_seconds: None,
            arrival_rate: None,
            completion_rate: None,
            drain_eta_seconds: None,
            capacity_key: None,
            retry_count: None,
            dead_letter_count: None,
            state,
        }
    }

    pub(super) const fn unknown(
        key: &'static str,
        source: &'static str,
        unit: &'static str,
        error_code: &'static str,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            meta: SignalMeta::unknown(source, unit, error_code),
            depth: None,
            oldest_age_seconds: None,
            arrival_rate: None,
            completion_rate: None,
            drain_eta_seconds: None,
            capacity_key: None,
            retry_count: None,
            dead_letter_count: None,
            state: QueueState::Unknown,
        }
    }

    #[cfg(test)]
    pub(super) const fn not_configured(
        key: &'static str,
        source: &'static str,
        unit: &'static str,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            meta: SignalMeta::not_configured(source, unit),
            depth: None,
            oldest_age_seconds: None,
            arrival_rate: None,
            completion_rate: None,
            drain_eta_seconds: None,
            capacity_key: None,
            retry_count: None,
            dead_letter_count: None,
            state: QueueState::Unknown,
        }
    }

    #[cfg(test)]
    pub(super) fn with_observed_flow(
        mut self,
        oldest_age_seconds: Option<f64>,
        arrival_rate: f64,
        completion_rate: f64,
        capacity_key: Option<&'static str>,
        retry_count: Option<u64>,
        dead_letter_count: Option<u64>,
    ) -> Self {
        if !self.meta.known
            || !arrival_rate.is_finite()
            || !completion_rate.is_finite()
            || arrival_rate < 0.0
            || completion_rate < 0.0
        {
            return self;
        }
        self.oldest_age_seconds = oldest_age_seconds.filter(|age| age.is_finite() && *age >= 0.0);
        self.arrival_rate = Some(arrival_rate);
        self.completion_rate = Some(completion_rate);
        self.drain_eta_seconds = match self.depth {
            Some(depth) if depth > 0.0 && completion_rate > arrival_rate => {
                Some(depth / (completion_rate - arrival_rate))
            }
            _ => None,
        };
        self.capacity_key = capacity_key;
        self.retry_count = retry_count;
        self.dead_letter_count = dead_letter_count;
        self
    }
}

#[derive(Serialize)]
pub(super) struct DependencyObservation {
    pub(super) key: &'static str,
    owner: &'static str,
    pub(super) kind: &'static str,
    pub(super) required: bool,
    pub(super) meta: SignalMeta,
    pub(super) state: DependencyState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error_ratio: Option<f64>,
}

impl DependencyObservation {
    pub(super) const fn new(
        key: &'static str,
        kind: &'static str,
        required: bool,
        meta: SignalMeta,
        state: DependencyState,
        error_ratio: Option<f64>,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            kind,
            required,
            meta,
            state,
            error_ratio,
        }
    }
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum DependencyState {
    Available,
    Degraded,
    Unavailable,
    Unknown,
    NotConfigured,
}

#[derive(Serialize)]
pub(super) struct SloInput {
    pub(super) key: &'static str,
    owner: &'static str,
    pub(super) meta: SignalMeta,
    pub(super) objective: f64,
    pub(super) total: f64,
    pub(super) good: f64,
    pub(super) bad: f64,
}

impl SloInput {
    pub(super) const fn new(
        key: &'static str,
        meta: SignalMeta,
        objective: f64,
        good: u64,
        bad: u64,
    ) -> Self {
        Self {
            key,
            owner: OWNER,
            meta,
            objective,
            total: (good + bad) as f64,
            good: good as f64,
            bad: bad as f64,
        }
    }
}

#[derive(Serialize)]
pub(super) struct ControlDescriptor {
    key: &'static str,
}

pub(super) fn derive_owner_status(
    capacities: &[CapacityObservation; 4],
    queues: &[QueueObservation; 3],
    dependencies: &[DependencyObservation; 3],
    slo_inputs: &[SloInput; 4],
) -> OwnerStatus {
    if dependencies
        .iter()
        .any(|dep| dep.required && dep.state == DependencyState::Unavailable)
    {
        return OwnerStatus::Unavailable;
    }
    let slo_burn = slo_inputs
        .iter()
        .any(|slo| slo.total >= 10.0 && slo.bad / slo.total > 1.0 - slo.objective);
    let dependency_degraded = dependencies.iter().any(|dep| {
        if dep.required {
            dep.state != DependencyState::Available
        } else {
            matches!(
                dep.state,
                DependencyState::Degraded | DependencyState::Unavailable
            )
        }
    });
    if dependency_degraded
        || capacities.iter().any(|capacity| {
            capacity.meta.availability != Availability::NotConfigured
                && capacity.state != CapacityState::Normal
        })
        || queues.iter().any(|queue| {
            queue.meta.availability != Availability::NotConfigured
                && matches!(
                    queue.state,
                    QueueState::Growing | QueueState::NotConverging | QueueState::Unknown
                )
        })
        || slo_burn
    {
        return OwnerStatus::Degraded;
    }
    OwnerStatus::Healthy
}

pub(super) fn format_timestamp(millis: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(millis)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}
