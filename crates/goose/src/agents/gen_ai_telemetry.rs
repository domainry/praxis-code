use crate::session::Session;
use oi_kit_providers::conversation::token_usage::{ProviderUsage, Usage};
use oi_kit_providers::model::ModelConfig;
use tracing::Span;

pub(super) fn record_usage(span: &Span, usage: &Usage) {
    if let Some(tokens) = usage.input_tokens {
        span.record("gen_ai.usage.input_tokens", tokens);
    }
    if let Some(tokens) = usage.output_tokens {
        span.record("gen_ai.usage.output_tokens", tokens);
    }
    if let Some(tokens) = usage.cache_read_input_tokens {
        span.record("gen_ai.usage.cache_read.input_tokens", tokens);
    }
    if let Some(tokens) = usage.cache_write_input_tokens {
        span.record("gen_ai.usage.cache_creation.input_tokens", tokens);
    }
}

pub(super) fn record_provider_usage(span: &Span, usage: &ProviderUsage) {
    record_usage(span, &usage.usage);
}

pub(super) fn record_request_params(span: &Span, model_config: &ModelConfig) {
    if let Some(temperature) = model_config.temperature {
        span.record("gen_ai.request.temperature", temperature as f64);
    }
    if let Some(max_tokens) = model_config.max_tokens {
        span.record("gen_ai.request.max_tokens", max_tokens as i64);
    }
}

pub(super) fn agent_name(_session: &Session) -> &str {
    "goose"
}

#[cfg(test)]
pub(super) mod test_support {
    use serde_json::{Map, Number, Value};
    use std::fmt;
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{subscriber::DefaultGuard, Subscriber};
    use tracing_subscriber::layer::Context;
    use tracing_subscriber::registry::LookupSpan;
    use tracing_subscriber::Layer;

    #[derive(Clone)]
    pub struct SpanFieldCapture {
        span_name: &'static str,
        fields: Arc<Mutex<Map<String, Value>>>,
    }

    impl SpanFieldCapture {
        pub fn new(span_name: &'static str) -> Self {
            Self {
                span_name,
                fields: Arc::new(Mutex::new(Map::new())),
            }
        }

        pub fn fields(&self) -> Map<String, Value> {
            self.fields.lock().unwrap().clone()
        }

        pub fn set_default(self) -> DefaultGuard {
            use tracing_subscriber::prelude::*;

            tracing::subscriber::set_default(tracing_subscriber::registry().with(self))
        }
    }

    impl<S> Layer<S> for SpanFieldCapture
    where
        S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
            if attrs.metadata().name() == self.span_name {
                attrs.record(&mut FieldVisitor {
                    fields: &self.fields,
                });
            }
        }

        fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
            if ctx
                .span(id)
                .is_some_and(|span| span.metadata().name() == self.span_name)
            {
                values.record(&mut FieldVisitor {
                    fields: &self.fields,
                });
            }
        }
    }

    struct FieldVisitor<'a> {
        fields: &'a Mutex<Map<String, Value>>,
    }

    impl FieldVisitor<'_> {
        fn insert(&self, field: &Field, value: Value) {
            self.fields
                .lock()
                .unwrap()
                .insert(field.name().to_string(), value);
        }
    }

    impl Visit for FieldVisitor<'_> {
        fn record_i64(&mut self, field: &Field, value: i64) {
            self.insert(field, Value::Number(value.into()));
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            self.insert(field, Value::Number(value.into()));
        }

        fn record_f64(&mut self, field: &Field, value: f64) {
            if let Some(value) = Number::from_f64(value) {
                self.insert(field, Value::Number(value));
            }
        }

        fn record_bool(&mut self, field: &Field, value: bool) {
            self.insert(field, Value::Bool(value));
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            self.insert(field, Value::String(value.to_string()));
        }

        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.insert(field, Value::String(format!("{value:?}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_recipe(title: &str) -> crate::recipe::Recipe {
        serde_json::from_value(serde_json::json!({
            "title": title,
            "description": "test recipe",
            "instructions": "do stuff",
        }))
        .unwrap()
    }

    #[test]
    fn record_request_params_records_temperature_and_max_tokens() {
        let capture = test_support::SpanFieldCapture::new("test_span");
        let _guard = capture.clone().set_default();

        let config = ModelConfig::new("test-model")
            .with_temperature(Some(0.5))
            .with_max_tokens(Some(4096));
        let span = tracing::info_span!(
            "test_span",
            "gen_ai.request.temperature" = tracing::field::Empty,
            "gen_ai.request.max_tokens" = tracing::field::Empty,
        );
        record_request_params(&span, &config);

        let fields = capture.fields();
        assert_eq!(fields["gen_ai.request.temperature"], 0.5);
        assert_eq!(fields["gen_ai.request.max_tokens"], 4096);
    }

    #[test]
    fn record_request_params_skips_none_values() {
        let capture = test_support::SpanFieldCapture::new("test_span");
        let _guard = capture.clone().set_default();

        let config = ModelConfig::new("test-model");
        let span = tracing::info_span!(
            "test_span",
            "gen_ai.request.temperature" = tracing::field::Empty,
            "gen_ai.request.max_tokens" = tracing::field::Empty,
        );
        record_request_params(&span, &config);

        let fields = capture.fields();
        assert!(!fields.contains_key("gen_ai.request.temperature"));
        assert!(!fields.contains_key("gen_ai.request.max_tokens"));
    }

    #[test]
    fn record_provider_usage_only_records_numeric_usage() {
        let capture = test_support::SpanFieldCapture::new("test_span");
        let _guard = capture.clone().set_default();

        let usage = ProviderUsage::new(
            "test-model".to_string(),
            Usage::new(Some(10), Some(20), None),
        )
        .with_finish_reasons(vec!["stop".to_string()])
        .with_response_id("resp-123".to_string())
        .with_request_id("req-456".to_string());

        let span = tracing::info_span!(
            "test_span",
            "gen_ai.usage.input_tokens" = tracing::field::Empty,
            "gen_ai.usage.output_tokens" = tracing::field::Empty,
        );
        record_provider_usage(&span, &usage);

        let fields = capture.fields();
        assert!(!fields.contains_key("gen_ai.response.model"));
        assert!(!fields.contains_key("gen_ai.response.finish_reasons"));
        assert!(!fields.contains_key("gen_ai.response.id"));
        assert!(!fields.contains_key("gen_ai.request.id"));
        assert_eq!(fields["gen_ai.usage.input_tokens"], 10);
        assert_eq!(fields["gen_ai.usage.output_tokens"], 20);
    }

    #[test]
    fn agent_name_does_not_record_user_owned_recipe_title() {
        let session = Session {
            recipe: Some(test_recipe("My Recipe")),
            ..Default::default()
        };
        assert_eq!(agent_name(&session), "goose");
    }

    #[test]
    fn agent_name_returns_goose_default() {
        let session = Session::default();
        assert_eq!(agent_name(&session), "goose");
    }
}
