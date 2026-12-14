use anyhow::Result;
use oi_kit_providers::conversation::token_usage::{ProviderUsage, Usage as TokenUsage};

use crate::agents::state_machine::{ConversationEffect, GooseEffect};
use crate::conversation::message::MessageUsage;
use crate::conversation::Conversation;
use crate::providers::base::ProviderExecutionRoute;
use crate::session::{Session, SessionManager};

fn attach_to_last_assistant(effects: &mut [GooseEffect], usage: &ProviderUsage) {
    let Some(message) = effects.iter_mut().rev().find_map(|effect| match effect {
        GooseEffect::Conversation(ConversationEffect::AppendMessage(message))
            if message.role == rmcp::model::Role::Assistant && message.error_kind().is_none() =>
        {
            Some(message)
        }
        _ => None,
    }) else {
        return;
    };
    message.metadata.usage = Some(Box::new(MessageUsage::from_provider_usage(usage, false)));
}

pub(super) fn is_compaction(session: &Session, effects: &[GooseEffect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, GooseEffect::CompactConversation(_)))
        || session
            .conversation
            .as_ref()
            .is_some_and(oi_kit_agent::compaction::awaits_compaction_reply)
}

pub(super) fn enrich(effects: &mut [GooseEffect], compaction: bool) {
    for index in 0..effects.len() {
        let GooseEffect::RecordUsage(usage) = &effects[index] else {
            continue;
        };

        if !compaction {
            let usage = usage.clone();
            attach_to_last_assistant(effects, &usage);
        }
    }
}

pub(super) fn observation_message_id(effects: &[GooseEffect], compaction: bool) -> Option<String> {
    if compaction {
        return None;
    }
    effects.iter().rev().find_map(|effect| match effect {
        GooseEffect::Conversation(ConversationEffect::AppendMessage(message))
            if message.role == rmcp::model::Role::Assistant && message.error_kind().is_none() =>
        {
            message.id.clone()
        }
        _ => None,
    })
}

pub(super) async fn record(
    session_manager: &SessionManager,
    session: &Session,
    usage: &ProviderUsage,
    compaction: bool,
    message_id: Option<&str>,
) -> Result<()> {
    let ledger = MessageUsage::from_provider_usage(usage, compaction);
    let agent_provider = match session.provider_name.as_deref() {
        Some(provider) => match crate::providers::get_from_registry(provider).await {
            Ok(entry) if entry.execution_route() == ProviderExecutionRoute::ExternalAgent => {
                Some(provider)
            }
            _ => None,
        },
        None => None,
    };
    session_manager
        .record_usage_metrics(crate::session::session_manager::UsageMetricsRecord {
            session_id: &session.id,
            schedule_id: session.schedule_id.clone(),
            current_usage: usage.usage,
            model: &usage.model,
            ledger: &ledger,
            external_agent_provider: agent_provider,
            message_id,
        })
        .await?;
    Ok(())
}

pub(super) async fn estimate_context(conversation: &Conversation) -> Result<TokenUsage> {
    let tokens = crate::context_mgmt::count_context_tokens(conversation.messages()).await?;
    Ok(TokenUsage::new(Some(tokens), None, Some(tokens)))
}
