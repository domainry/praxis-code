use std::collections::HashSet;

use oi_kit_provider_types::conversation::message::{Message, ToolRequest};
use oi_kit_provider_types::conversation::unanswered_tool_requests;
use rmcp::model::{CallToolResult, ContentBlock};

pub fn pending_tool_requests(messages: &[Message]) -> impl Iterator<Item = &ToolRequest> {
    let mut seen = HashSet::new();
    unanswered_tool_requests(messages).filter(move |request| seen.insert(request.id.as_str()))
}

pub(crate) fn add_error_response(tool_responses: &mut Message, request: &ToolRequest, text: &str) {
    tool_responses.add_tool_response_with_metadata(
        request.id.clone(),
        Ok(CallToolResult::error(vec![ContentBlock::text(text)])),
        request.metadata.as_ref(),
    );
}
