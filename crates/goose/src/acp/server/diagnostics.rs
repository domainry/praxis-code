use super::*;
use crate::agents::GoosePlatform;
use crate::session::{generate_diagnostics, DiagnosticsLevel};

impl AcpConnection {
    pub(super) async fn on_get_diagnostics(
        &self,
        req: DiagnosticsGetRequest,
    ) -> Result<DiagnosticsGetResponse, agent_client_protocol::Error> {
        let level = diagnostics_level(&self.services.goose_platform, req.level)?;
        let report = generate_diagnostics(&self.services.session_manager, &req.session_id, level)
            .await
            .internal_err()?;
        let report = serde_json::to_value(report).internal_err()?;

        Ok(DiagnosticsGetResponse { report })
    }
}

fn diagnostics_level(
    platform: &GoosePlatform,
    requested: DiagnosticsReportLevel,
) -> Result<DiagnosticsLevel, agent_client_protocol::Error> {
    match (platform, requested) {
        (GoosePlatform::PraxisRuntime, DiagnosticsReportLevel::Full) => {
            Err(agent_client_protocol::Error::invalid_params()
                .data("Full diagnostics are unavailable in Praxis Runtime"))
        }
        (_, DiagnosticsReportLevel::Full) => Ok(DiagnosticsLevel::Full),
        (_, DiagnosticsReportLevel::Summary) => Ok(DiagnosticsLevel::Summary),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn praxis_runtime_rejects_full_diagnostics() {
        assert!(
            diagnostics_level(&GoosePlatform::PraxisRuntime, DiagnosticsReportLevel::Full,)
                .is_err()
        );
        assert!(matches!(
            diagnostics_level(
                &GoosePlatform::PraxisRuntime,
                DiagnosticsReportLevel::Summary,
            ),
            Ok(DiagnosticsLevel::Summary)
        ));
        assert!(matches!(
            diagnostics_level(&GoosePlatform::GooseCli, DiagnosticsReportLevel::Full),
            Ok(DiagnosticsLevel::Full)
        ));
    }
}
