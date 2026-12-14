pub mod anthropic {
    pub use oi_kit_providers::formats::anthropic::*;
}
#[cfg(feature = "aws-providers")]
pub mod bedrock;
pub mod databricks {
    pub use oi_kit_providers::formats::databricks::*;
}
pub mod gcpvertexai;
pub mod google {
    use anyhow::Result;
    use oi_kit_providers::conversation::message::Message;
    pub use oi_kit_providers::formats::google::*;
    use oi_kit_providers::model::ModelConfig;
    use rmcp::model::Tool;
    use serde_json::Value;

    use crate::config::Config;

    pub fn create_request(
        model_config: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<Value> {
        // Keep the product-owned thinking budget at this adapter boundary until the
        // Vertex/GCP provider receives it during construction.
        let thinking_budget = Config::global().get_optional_param("GEMINI25_THINKING_BUDGET")?;
        create_request_with_thinking_budget(model_config, system, messages, tools, thinking_budget)
    }
}
pub mod openrouter {
    pub use oi_kit_providers::openrouter_format::*;
}
pub mod snowflake {
    pub use oi_kit_providers::formats::snowflake::*;
}
