use crate::conversation::message::ToolResult;
use rmcp::model::{CallToolRequestParams, ErrorCode, ErrorData};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub fn serialize<T, S>(value: &ToolResult<T>, serializer: S) -> Result<S::Ok, S::Error>
where
    T: Serialize,
    S: Serializer,
{
    match value {
        Ok(val) => {
            let mut state = serializer.serialize_struct("ToolResult", 2)?;
            state.serialize_field("status", "success")?;
            state.serialize_field("value", val)?;
            state.end()
        }
        Err(err) => {
            let mut state = serializer.serialize_struct("ToolResult", 3)?;
            state.serialize_field("status", "error")?;
            state.serialize_field("error", &err.to_string())?;
            state.serialize_field("error_data", err)?;
            state.end()
        }
    }
}

#[derive(Deserialize)]
struct StoredToolError {
    #[serde(rename = "error")]
    _error: String,
    error_data: StoredErrorData,
}

impl StoredToolError {
    fn into_error(self) -> ErrorData {
        let Self {
            _error: _,
            error_data,
        } = self;
        ErrorData::new(error_data.code, error_data.message, error_data.data)
    }
}

#[derive(Deserialize)]
struct StoredErrorData {
    code: ErrorCode,
    message: String,
    // An explicit null contributes to ErrorData's display string.
    #[serde(default, deserialize_with = "deserialize_present_data")]
    data: Option<Value>,
}

fn deserialize_present_data<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

pub fn deserialize<'de, D>(deserializer: D) -> Result<ToolResult<CallToolRequestParams>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ResultFormat {
        SuccessWithCallToolRequestParams {
            status: String,
            value: CallToolRequestParams,
        },
        Error {
            status: String,
            #[serde(flatten)]
            error: StoredToolError,
        },
    }

    let format = ResultFormat::deserialize(deserializer)?;

    match format {
        ResultFormat::SuccessWithCallToolRequestParams { status, value } => {
            if status == "success" {
                Ok(Ok(value))
            } else {
                Err(serde::de::Error::custom(format!(
                    "Expected status 'success', got '{}'",
                    status
                )))
            }
        }
        ResultFormat::Error { status, error } => {
            if status == "error" {
                Ok(Err(error.into_error()))
            } else {
                Err(serde::de::Error::custom(format!(
                    "Expected status 'error', got '{}'",
                    status
                )))
            }
        }
    }
}

pub mod call_tool_result {
    use super::*;
    use crate::conversation::message::sanitize_tool_result_in_place;
    use rmcp::model::CallToolResult;

    pub fn serialize<S>(
        value: &ToolResult<CallToolResult>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        super::serialize(value, serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ToolResult<CallToolResult>, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum ResultFormat {
            SuccessWithCallToolResult {
                status: String,
                value: CallToolResult,
            },
            Error {
                status: String,
                #[serde(flatten)]
                error: StoredToolError,
            },
        }

        let format = ResultFormat::deserialize(deserializer)?;

        let mut result = match format {
            ResultFormat::SuccessWithCallToolResult { status, value } => {
                if status == "success" {
                    Ok(value)
                } else {
                    return Err(serde::de::Error::custom(format!(
                        "Expected status 'success', got '{}'",
                        status
                    )));
                }
            }
            ResultFormat::Error { status, error } => {
                if status == "error" {
                    Err(error.into_error())
                } else {
                    return Err(serde::de::Error::custom(format!(
                        "Expected status 'error', got '{}'",
                        status
                    )));
                }
            }
        };

        sanitize_tool_result_in_place(&mut result);
        Ok(result)
    }
}
