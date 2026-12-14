use oi_kit_provider_types::conversation::message::{ToolRequest, ToolResponse};
use rmcp::model::{ErrorCode, ErrorData};
use serde_json::{json, Value};
use test_case::test_case;

fn assert_error_round_trips(mut record: Value, expected: ErrorData) {
    for _ in 0..3 {
        let request: ToolRequest =
            serde_json::from_value(json!({"id": "call", "toolCall": record})).unwrap();
        let response: ToolResponse =
            serde_json::from_value(json!({"id": "call", "toolResult": record})).unwrap();

        assert_eq!(request.tool_call.as_ref().unwrap_err(), &expected);
        assert_eq!(response.tool_result.as_ref().unwrap_err(), &expected);

        let request = serde_json::to_value(request).unwrap();
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(request["toolCall"], response["toolResult"]);
        record = request["toolCall"].clone();
        assert_eq!(
            record,
            json!({
                "status": "error",
                "error": expected.to_string(),
                "error_data": expected,
            }),
        );
    }
}

#[test_case(None; "without optional data")]
#[test_case(Some(json!({"retry": false, "details": ["tool unavailable"]})); "with nested data")]
#[test_case(Some(Value::Null); "with explicit null data")]
fn structured_tool_errors_take_precedence_and_round_trip(data: Option<Value>) {
    let error = ErrorData::new(ErrorCode(451), "Original error: tool unavailable", data);
    let record = json!({
        "status": "error",
        "error": "-32603: stale compatibility text",
        "error_data": error,
    });
    assert_error_round_trips(record, error);
}

#[test]
fn tool_errors_without_structured_error_data_are_rejected() {
    let record = json!({"status": "error", "error": "-32002: Tool not found"});

    assert!(serde_json::from_value::<ToolRequest>(json!({
        "id": "call",
        "toolCall": record,
    }))
    .is_err());
    assert!(serde_json::from_value::<ToolResponse>(json!({
        "id": "call",
        "toolResult": record,
    }))
    .is_err());
}
