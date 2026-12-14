use super::contract::{
    Availability, CapacityState, DependencyState, ObservationEnvelope, OwnerStatus, QueueState,
    MODULE, OWNER, TOPOLOGY,
};
use std::fmt::Write;

const METRIC_FAMILIES: [&str; 28] = [
    "domainry_owner_status",
    "domainry_owner_signal_availability",
    "domainry_owner_capacity_state",
    "domainry_owner_capacity_current",
    "domainry_owner_capacity_limit",
    "domainry_owner_capacity_effective_limit",
    "domainry_owner_capacity_reserved",
    "domainry_owner_capacity_headroom",
    "domainry_owner_capacity_utilization_ratio",
    "domainry_owner_capacity_arrival_rate",
    "domainry_owner_capacity_completion_rate",
    "domainry_owner_capacity_net_growth_rate",
    "domainry_owner_capacity_drain_eta_seconds",
    "domainry_owner_capacity_exhaustion_eta_seconds",
    "domainry_owner_queue_state",
    "domainry_owner_queue_depth",
    "domainry_owner_queue_oldest_age_seconds",
    "domainry_owner_queue_arrival_rate",
    "domainry_owner_queue_completion_rate",
    "domainry_owner_queue_drain_eta_seconds",
    "domainry_owner_queue_retry_count",
    "domainry_owner_queue_dead_letter_count",
    "domainry_owner_dependency_state",
    "domainry_owner_dependency_error_ratio",
    "domainry_owner_slo_objective",
    "domainry_owner_slo_total",
    "domainry_owner_slo_good",
    "domainry_owner_slo_bad",
];

pub(crate) fn write_openmetrics(snapshot: &ObservationEnvelope) -> String {
    let owner = &snapshot.owners[0];
    let mut output = String::new();
    for name in METRIC_FAMILIES {
        let _ = writeln!(
            output,
            "# HELP {name} Source-owned Runtime monitoring value."
        );
        let _ = writeln!(output, "# TYPE {name} gauge");
    }
    write_metric(
        &mut output,
        "domainry_owner_status",
        &[("owner", OWNER), ("module", MODULE), ("topology", TOPOLOGY)],
        match owner.status {
            OwnerStatus::Healthy => 0.0,
            OwnerStatus::Degraded => 1.0,
            OwnerStatus::Unavailable => 2.0,
        },
    );
    for capacity in &owner.capacities {
        write_availability(
            &mut output,
            "capacity",
            capacity.key,
            capacity.meta.availability,
        );
        write_metric(
            &mut output,
            "domainry_owner_capacity_state",
            &[("owner", OWNER), ("key", capacity.key)],
            match capacity.state {
                CapacityState::Normal => 0.0,
                CapacityState::Warning => 1.0,
                CapacityState::Critical => 2.0,
                CapacityState::Exhausted => 3.0,
                CapacityState::Unknown => 4.0,
            },
        );
        let capacity_labels = [("owner", OWNER), ("key", capacity.key)];
        for (metric_name, value) in [
            ("domainry_owner_capacity_current", capacity.current),
            ("domainry_owner_capacity_limit", capacity.configured_limit),
            (
                "domainry_owner_capacity_effective_limit",
                capacity.effective_limit,
            ),
            ("domainry_owner_capacity_reserved", capacity.reserved),
            ("domainry_owner_capacity_headroom", capacity.headroom),
            (
                "domainry_owner_capacity_utilization_ratio",
                capacity.utilization_ratio,
            ),
            (
                "domainry_owner_capacity_arrival_rate",
                capacity.arrival_rate,
            ),
            (
                "domainry_owner_capacity_completion_rate",
                capacity.completion_rate,
            ),
            (
                "domainry_owner_capacity_net_growth_rate",
                capacity.net_growth_rate,
            ),
            (
                "domainry_owner_capacity_drain_eta_seconds",
                capacity.drain_eta_seconds,
            ),
            (
                "domainry_owner_capacity_exhaustion_eta_seconds",
                capacity.exhaustion_eta_seconds,
            ),
        ] {
            if let Some(value) = value {
                write_metric(&mut output, metric_name, &capacity_labels, value);
            }
        }
    }
    for queue in &owner.queues {
        write_availability(&mut output, "queue", queue.key, queue.meta.availability);
        write_metric(
            &mut output,
            "domainry_owner_queue_state",
            &[("owner", OWNER), ("key", queue.key)],
            match queue.state {
                QueueState::Converging => 0.0,
                QueueState::Stable => 1.0,
                QueueState::Growing => 2.0,
                QueueState::NotConverging => 3.0,
                QueueState::Unknown => 4.0,
            },
        );
        let queue_labels = [("owner", OWNER), ("key", queue.key)];
        for (metric_name, value) in [
            ("domainry_owner_queue_depth", queue.depth),
            (
                "domainry_owner_queue_oldest_age_seconds",
                queue.oldest_age_seconds,
            ),
            ("domainry_owner_queue_arrival_rate", queue.arrival_rate),
            (
                "domainry_owner_queue_completion_rate",
                queue.completion_rate,
            ),
            (
                "domainry_owner_queue_drain_eta_seconds",
                queue.drain_eta_seconds,
            ),
            (
                "domainry_owner_queue_retry_count",
                queue.retry_count.map(|count| count as f64),
            ),
            (
                "domainry_owner_queue_dead_letter_count",
                queue.dead_letter_count.map(|count| count as f64),
            ),
        ] {
            if let Some(value) = value {
                write_metric(&mut output, metric_name, &queue_labels, value);
            }
        }
    }
    for dependency in &owner.dependencies {
        write_availability(
            &mut output,
            "dependency",
            dependency.key,
            dependency.meta.availability,
        );
        write_metric(
            &mut output,
            "domainry_owner_dependency_state",
            &[
                ("owner", OWNER),
                ("key", dependency.key),
                ("kind", dependency.kind),
            ],
            match dependency.state {
                DependencyState::Available => 0.0,
                DependencyState::Degraded => 1.0,
                DependencyState::Unavailable => 2.0,
                DependencyState::Unknown => 3.0,
                DependencyState::NotConfigured => 4.0,
            },
        );
        if let Some(error_ratio) = dependency.error_ratio {
            write_metric(
                &mut output,
                "domainry_owner_dependency_error_ratio",
                &[
                    ("owner", OWNER),
                    ("key", dependency.key),
                    ("kind", dependency.kind),
                ],
                error_ratio,
            );
        }
    }
    for slo in &owner.slo_inputs {
        write_availability(&mut output, "slo", slo.key, slo.meta.availability);
        for (metric_name, value) in [
            ("domainry_owner_slo_objective", slo.objective),
            ("domainry_owner_slo_total", slo.total),
            ("domainry_owner_slo_good", slo.good),
            ("domainry_owner_slo_bad", slo.bad),
        ] {
            write_metric(
                &mut output,
                metric_name,
                &[("owner", OWNER), ("key", slo.key)],
                value,
            );
        }
    }
    output
}

fn write_availability(
    output: &mut String,
    signal_kind: &'static str,
    key: &'static str,
    availability: Availability,
) {
    write_metric(
        output,
        "domainry_owner_signal_availability",
        &[("owner", OWNER), ("signal_kind", signal_kind), ("key", key)],
        match availability {
            Availability::Available => 0.0,
            Availability::Stale => 1.0,
            Availability::Unknown => 2.0,
            Availability::NotConfigured => 3.0,
        },
    );
}

fn write_metric(output: &mut String, name: &str, labels: &[(&str, &str)], value: f64) {
    let _ = write!(output, "{name}{{");
    for (index, (label_key, label_value)) in labels.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        let _ = write!(output, "{label_key}=\"{label_value}\"");
    }
    let _ = writeln!(output, "}} {value}");
}
