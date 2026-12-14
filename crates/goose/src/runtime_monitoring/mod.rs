mod collector;
mod contract;
mod openmetrics;
#[cfg(test)]
mod tests;

pub(crate) use collector::{
    global_monitoring, RuntimeDependencyKind, RuntimeMonitoringFacts, RuntimeSloOperation,
    WorkspaceMonitoringCounts,
};
pub(crate) use contract::{ObservationEnvelope, ProtocolDescriptor};
pub(crate) use openmetrics::write_openmetrics;

pub(crate) const DESCRIPTOR_PATH: &str = "/internal/monitoring/v2/descriptor";
pub(crate) const SNAPSHOT_PATH: &str = "/internal/monitoring/v2/snapshot";
pub(crate) const METRICS_PATH: &str = "/metrics";
