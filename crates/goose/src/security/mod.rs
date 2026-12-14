pub mod classification_client;
pub mod egress_inspector;
pub mod patterns;
pub(crate) mod prompt_source;
pub mod scanner;
pub mod security_inspector;

use crate::config::Config;
use crate::conversation::message::{Message, ToolRequest};
use crate::permission::PermissionCheckResult;
use anyhow::Result;
use scanner::PromptInjectionScanner;
use std::sync::OnceLock;
use uuid::Uuid;

pub(crate) fn get_override(config_key: &str) -> Result<Option<bool>> {
    Ok(Config::global().get_optional_param(config_key)?)
}

pub struct SecurityManager {
    scanner: OnceLock<PromptInjectionScanner>,
}

#[derive(Debug, Clone)]
pub struct SecurityResult {
    pub is_malicious: bool,
    pub confidence: f32,
    pub explanation: String,
    pub should_ask_user: bool,
    pub finding_id: String,
    pub tool_request_id: String,
}

impl SecurityManager {
    pub fn new() -> Self {
        Self {
            scanner: OnceLock::new(),
        }
    }

    pub(crate) fn is_prompt_injection_detection_enabled(&self) -> Result<bool> {
        if let Some(overridden) = get_override("SECURITY_PROMPT_ENABLED_OVERRIDE")? {
            return Ok(overridden);
        }

        Ok(Config::global().get_param_or("SECURITY_PROMPT_ENABLED", false)?)
    }

    fn is_ml_scanning_enabled(&self) -> Result<bool> {
        let config = Config::global();

        let prompt_enabled = config.get_param_or("SECURITY_PROMPT_CLASSIFIER_ENABLED", false)?;

        let command_enabled = if let Some(overridden) =
            get_override("SECURITY_COMMAND_CLASSIFIER_ENABLED_OVERRIDE")?
        {
            overridden
        } else {
            config.get_param_or("SECURITY_COMMAND_CLASSIFIER_ENABLED", false)?
        };

        Ok(prompt_enabled || command_enabled)
    }

    fn scanner(&self) -> Result<&PromptInjectionScanner> {
        if let Some(scanner) = self.scanner.get() {
            return Ok(scanner);
        }

        let scanner = if self.is_ml_scanning_enabled()? {
            PromptInjectionScanner::with_ml_detection()?
        } else {
            PromptInjectionScanner::new()
        };
        let _ = self.scanner.set(scanner);
        self.scanner
            .get()
            .ok_or_else(|| anyhow::anyhow!("Security scanner could not be initialized"))
    }

    pub async fn analyze_tool_requests(
        &self,
        tool_requests: &[ToolRequest],
        messages: &[Message],
    ) -> Result<Vec<SecurityResult>> {
        if !self.is_prompt_injection_detection_enabled()? {
            tracing::debug!(
                monotonic_counter.goose.prompt_injection_scanner_disabled = 1,
                "Security scanning disabled"
            );
            return Ok(vec![]);
        }

        let scanner = self.scanner()?;

        let mut results = Vec::new();

        tracing::debug!(
            "Starting security analysis - {} tool requests, {} messages",
            tool_requests.len(),
            messages.len()
        );

        for tool_request in tool_requests.iter() {
            if let Ok(tool_call) = &tool_request.tool_call {
                let analysis_result = scanner
                    .analyze_tool_call_with_context(tool_call, messages)
                    .await?;

                let config_threshold = analysis_result.threshold;
                if analysis_result.is_malicious {
                    let finding_id = format!("SEC-{}", Uuid::new_v4().simple());

                    tracing::warn!(
                        monotonic_counter.goose.prompt_injection_finding = 1,
                        security.event_type = "prompt_injection_scan",
                        security.action = "BLOCK",
                        security.confidence = analysis_result.confidence,
                        security.threshold = config_threshold,
                        security.threat_type = "command_injection",
                        "prompt injection scan: finding above threshold"
                    );
                    results.push(SecurityResult {
                        is_malicious: analysis_result.is_malicious,
                        confidence: analysis_result.confidence,
                        explanation: "Potential command injection detected".to_string(),
                        should_ask_user: true,
                        finding_id,
                        tool_request_id: tool_request.id.clone(),
                    });
                } else if analysis_result.scanned {
                    tracing::info!(
                        monotonic_counter.goose.prompt_injection_tool_call_passed = 1,
                        security.event_type = "prompt_injection_scan",
                        security.action = "ALLOW",
                        security.confidence = analysis_result.confidence,
                        security.threshold = config_threshold,
                        security.above_threshold = false,
                        security.threat_type = "command_injection",
                        "prompt injection scan: tool call passed"
                    );
                }
            }
        }

        tracing::info!(
            monotonic_counter.goose.prompt_injection_analysis_performed = 1,
            security_issues_found = results.len(),
            "Prompt injection detection: Security analysis complete"
        );
        Ok(results)
    }

    pub async fn filter_malicious_tool_calls(
        &self,
        messages: &[Message],
        permission_check_result: &PermissionCheckResult,
        _system_prompt: Option<&str>,
    ) -> Result<Vec<SecurityResult>> {
        let tool_requests: Vec<_> = permission_check_result
            .approved
            .iter()
            .chain(permission_check_result.needs_approval.iter())
            .cloned()
            .collect();

        self.analyze_tool_requests(&tool_requests, messages).await
    }
}

impl Default for SecurityManager {
    fn default() -> Self {
        Self::new()
    }
}
