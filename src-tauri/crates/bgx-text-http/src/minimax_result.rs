//! MiniMax native structured submission shared by the host, independent window and CLI.
use bgx_creator_contract::{resolve_schema_document, SchemaDocument};
use serde_json::{json, Value};

pub fn anthropic_input_schema(schema: &Value) -> Result<Value, String> {
    if !schema.is_object() {
        return Err("output schema is not a JSON object".to_string());
    }
    let no_external = |_: &str| -> Option<&Value> { None };
    let document = SchemaDocument {
        file: "text_output_schema",
        root: schema,
        external: &no_external,
    };
    resolve_schema_document(&document)
}

pub const RESULT_TOOL: &str = "submit_result";
pub const RESULT_CALL_COUNT: usize = 1;

pub struct ResultEnvelope {
    wire_schema: Value,
    wrapped: bool,
    tools: Value,
    choice: Value,
    sentence: String,
    pub budget: String,
}

impl ResultEnvelope {
    pub fn new(schema: &Value) -> Result<Self, String> {
        let resolved = anthropic_input_schema(schema)?;
        // Anthropic tool input is an object. Non-object business values use one declared
        // transport member; the host receives the original value unchanged.
        let wrapped = resolved["type"] != "object";
        let wire_schema = if wrapped {
            json!({"type":"object","additionalProperties":false,
                "properties":{"result":resolved},"required":["result"]})
        } else {
            resolved
        };
        let tools = json!([{"name":RESULT_TOOL,
            "description":format!("Submit the entire requested result in exactly {RESULT_CALL_COUNT} call. Preserve every member name, container type, nesting level and JSON value type declared by input_schema. Fill actual values directly; do not move nested members to a parent object or encode objects into text fields."),
            "input_schema":wire_schema}]);
        let choice = json!({"type":"auto"});
        let mut sentence = format!("本次回复恰好调用 {RESULT_TOOL} {RESULT_CALL_COUNT} 次提交全部结果，不能拆成多次调用。参数结构和字段类型以 input_schema 为准：完整保留合同声明的成员名称、容器类型和层级，不把嵌套字段移到父对象。直接填写实际值，不把对象另行编码成字符串。工具调用使用标准 JSON，不另写文本形式的结果。");
        if wrapped {
            sentence.push_str(
                "本次工具的 result 字段承载原始结果值，保持其中数组、标量或对象的原始类型。",
            );
        }
        let budget = json!({"system":sentence,"tools":tools,"tool_choice":choice}).to_string();
        Ok(Self {
            wire_schema,
            wrapped,
            tools,
            choice,
            sentence,
            budget,
        })
    }

    pub fn apply(&self, body: &mut Value, thinking_enabled: bool) -> Result<(), String> {
        if thinking_enabled {
            return Err(
                "MiniMax 结构化输出需要关闭思考模式；本次请求同时开启了思考，没有发送。".into(),
            );
        }
        let object = body
            .as_object_mut()
            .ok_or("request body is not a JSON object")?;
        if ["tools", "tool_choice", "response_format"]
            .iter()
            .any(|key| object.contains_key(*key))
        {
            return Err("MINIMAX_RESULT_SUBMISSION_FIELDS_CONFLICT".into());
        }
        let system = object.get("system").and_then(Value::as_str).unwrap_or("");
        let system = if system.is_empty() {
            self.sentence.clone()
        } else {
            format!("{system}\n{}", self.sentence)
        };
        object.insert("system".into(), json!(system));
        object.insert("tools".into(), self.tools.clone());
        object.insert("tool_choice".into(), self.choice.clone());
        Ok(())
    }

    pub fn accept_input(&self, input: &Value) -> Result<String, String> {
        bgx_creator_contract::schema_value::check_value(&self.wire_schema, input, "$")
            .map_err(|error| error.to_string())?;
        let result = if self.wrapped {
            &input["result"]
        } else {
            input
        };
        serde_json::to_string(result).map_err(|error| error.to_string())
    }

    pub fn audit(&self, schema_name: &str, digest: &str, schema: &Value) -> Value {
        json!({"delivery":"nativeToolInput","schemaName":schema_name,
            "schemaDigest":digest,"outputSchema":schema,
            "schemaPresentation":"nativeToolInput","nativeSchemaSent":true,
            "schemaDigestKind":"formalContractValue","inputSchema":self.wire_schema,
            "toolName":RESULT_TOOL,"toolChoice":self.choice,"wrappedResult":self.wrapped,
            "submissionInstruction":self.sentence})
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructuredOutputFailure {
    pub code: &'static str,
    pub message: String,
    pub raw: Option<Value>,
}

impl StructuredOutputFailure {
    pub fn new(code: &'static str, message: impl Into<String>, raw: Option<&Value>) -> Self {
        Self {
            code,
            message: message.into(),
            raw: raw.cloned(),
        }
    }
}

/// Parse the native result with the same prepared envelope that was actually sent.
pub fn parse_prepared_output_response(
    text: &str,
    prepared: &ResultEnvelope,
) -> Result<(String, Option<String>, Value), StructuredOutputFailure> {
    parse_prepared_output_response_with(text, prepared, |_| None)
}

pub fn parse_prepared_output_response_with(
    text: &str,
    prepared: &ResultEnvelope,
    normalize_input: impl FnOnce(&Value) -> Option<Value>,
) -> Result<(String, Option<String>, Value), StructuredOutputFailure> {
    let v: Value = serde_json::from_str(text).map_err(|e| {
        StructuredOutputFailure::new(
            "MINIMAX_RESPONSE_NOT_JSON",
            format!("JSON 解析失败: {e}"),
            None,
        )
    })?;
    if v.get("type").and_then(|t| t.as_str()) == Some("error") {
        let msg = v
            .pointer("/error/message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown anthropic error");
        return Err(StructuredOutputFailure::new(
            "MINIMAX_VENDOR_ERROR",
            msg,
            Some(&v),
        ));
    }
    let finish_reason = v
        .get("stop_reason")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());
    let Some(blocks) = v.get("content").and_then(|c| c.as_array()) else {
        return Err(StructuredOutputFailure::new(
            "MINIMAX_CONTENT_MISSING",
            "模型返回成功但没有内容，这次没有保存。请重试。",
            Some(&v),
        ));
    };
    if !matches!(finish_reason.as_deref(), Some("tool_use" | "end_turn")) {
        return Err(StructuredOutputFailure::new(
            "MINIMAX_STRUCTURED_INCOMPLETE",
            "模型没有完整提交结果，这次没有保存。请重试。",
            Some(&v),
        ));
    }
    let calls: Vec<_> = blocks
        .iter()
        .filter(|block| block["type"] == "tool_use")
        .collect();
    if calls.len() != RESULT_CALL_COUNT || calls[0]["name"] != RESULT_TOOL {
        return Err(StructuredOutputFailure::new(
            "MINIMAX_STRUCTURED_CHANNEL_INVALID",
            "模型没有通过本次要求的结构化通道提交一份结果，这次没有保存。请重试。",
            Some(&v),
        ));
    }
    let input = calls[0].get("input").ok_or_else(|| {
        StructuredOutputFailure::new(
            "MINIMAX_STRUCTURED_INPUT_MISSING",
            "模型返回的结构化结果缺少内容，这次没有保存。",
            Some(&v),
        )
    })?;
    let normalized = normalize_input(input);
    let content = prepared.accept_input(normalized.as_ref().unwrap_or(input)).map_err(|error| {
        tracing::warn!(log_code="MINIMAX_STRUCTURED_SCHEMA_MISMATCH", diagnostic=%error, "native result violated the sent contract");
        StructuredOutputFailure::new("MINIMAX_STRUCTURED_SCHEMA_MISMATCH", format!("模型返回的结果不符合字段要求：{error}"), Some(&v))
    })?;
    // The declared result tool and its entire input have both passed acceptance.
    // This completes the structured text reply; the official tool stop remains in raw.
    Ok((content, Some("stop".to_owned()), v))
}
