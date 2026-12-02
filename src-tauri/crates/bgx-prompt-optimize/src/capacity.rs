use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The canvas supplies its current duration and the shared reminder thresholds.
/// Requests without a canvas duration omit this context entirely.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CapacityContext {
    pub current_sec: f64,
    pub split_sec: u32,
    pub heavy_sec: u32,
    pub decision_of_task_id: Option<String>,
    pub segment: Option<SegmentContext>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SegmentContext {
    pub index: usize,
    pub total: usize,
    pub start_state: String,
    pub end_state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub title: String,
    pub duration_sec: u32,
    pub beats: String,
}

pub const ESTIMATION_GUIDE: &str = "估算完整呈现原稿与本次要求所需时间，考虑说完台词、停顿与反应、动作起落、转场和情绪停留。用户在原文或要求中指定时长或明确不拆时标记 userSpecified。内容方法说明了估时和切分方式时沿用，其他部分按上述基准。超过拆段提醒线时给一套分段大纲，切在句末、动作落定、话题或场景自然转换处。每段独立成立；对白、旁白和画内文字在 beats 中逐字归入且只归入一段，写清新增内容属于哪段。handoffStates 依次给出每段共用的起止状态。";
pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "requiredSec":{"type":"integer","minimum":1},
        "userSpecified":{"type":"boolean"},"reason":{"type":"string"},
        "handoffStates":{"type":"array","items":{"type":"string"}},
        "segments":{"type":"array","items":{"type":"object","properties":{
            "title":{"type":"string"},"durationSec":{"type":"integer"},"beats":{"type":"string"}
        },"required":["title","durationSec","beats"]}}
    }})
}

pub const MIN_SEGMENTS: usize = 2;
pub const MAX_SEGMENTS: usize = 8;
pub const MIN_SEGMENT_SECONDS: u32 = 1;

/// The confirmation request asks for a plan, while the first request can return just an estimate.
pub fn segment_plan_schema(max_seconds: u32) -> Value {
    let mut value = schema();
    let fields = value["properties"].as_object_mut().expect("capacity schema properties");
    for field in ["requiredSec", "userSpecified", "reason"] {
        fields.remove(field);
    }
    let segments = fields.get_mut("segments").expect("capacity segments");
    segments["minItems"] = json!(MIN_SEGMENTS);
    segments["maxItems"] = json!(MAX_SEGMENTS);
    segments["items"]["properties"]["durationSec"]["minimum"] = json!(MIN_SEGMENT_SECONDS);
    segments["items"]["properties"]["durationSec"]["maximum"] = json!(max_seconds);
    let states = fields.get_mut("handoffStates").expect("capacity handoffs");
    states["minItems"] = json!(MIN_SEGMENTS + 1);
    states["maxItems"] = json!(MAX_SEGMENTS + 1);
    value["required"] = json!(["segments", "handoffStates"]);
    value
}

/// Structural problems are useful for repair and display. They do not determine whether to keep a reply.
pub fn segment_plan_problems(raw: &Value, max_seconds: u32) -> Vec<String> {
    let mut problems = Vec::new();
    let segments = raw["segments"].as_array();
    let states = raw["handoffStates"].as_array();
    if let Some(segments) = segments {
        if !(MIN_SEGMENTS..=MAX_SEGMENTS).contains(&segments.len()) {
            problems.push(format!("segments: expected {MIN_SEGMENTS}–{MAX_SEGMENTS}, got {}", segments.len()));
        }
        for (index, segment) in segments.iter().enumerate() {
            for key in ["title", "beats"] {
                if !segment[key].as_str().is_some_and(|text| !text.trim().is_empty()) {
                    problems.push(format!("segments[{index}].{key}: expected nonempty text"));
                }
            }
            if !segment["durationSec"].as_u64().is_some_and(|seconds|
                (u64::from(MIN_SEGMENT_SECONDS)..=u64::from(max_seconds)).contains(&seconds)) {
                problems.push(format!("segments[{index}].durationSec: expected integer {MIN_SEGMENT_SECONDS}–{max_seconds}, got {}", segment["durationSec"]));
            }
        }
    } else {
        problems.push("segments: expected array".into());
    }
    if let Some(states) = states {
        if let Some(segments) = segments {
            if states.len() != segments.len() + 1 {
                problems.push(format!("handoffStates: expected {} for {} segments, got {}", segments.len() + 1, segments.len(), states.len()));
            }
        }
        for (index, state) in states.iter().enumerate() {
            if !state.as_str().is_some_and(|text| !text.trim().is_empty()) {
                problems.push(format!("handoffStates[{index}]: expected nonempty text"));
            }
        }
    } else {
        problems.push("handoffStates: expected array".into());
    }
    problems
}

impl CapacityContext {
    pub fn assess(&self) -> bool {
        self.decision_of_task_id.is_none() && self.segment.is_none()
    }

    pub fn verdict(&self, raw: &Value) -> Value {
        if !self.assess() {
            return json!({"verdict":"decided"});
        }
        let Some(seconds) = raw["requiredSec"].as_u64().filter(|n| *n > 0) else {
            return json!({"verdict":"missing"});
        };
        let mut decision = json!({"verdict":"fits","requiredSec":seconds,"reason":raw["reason"].as_str().unwrap_or("")});
        if raw["userSpecified"].as_bool() == Some(true) {
            decision["verdict"] = json!("userSpecified");
        } else if seconds > u64::from(self.split_sec) {
            let heavy = seconds > u64::from(self.heavy_sec);
            decision["level"] = json!(if heavy { "heavy" } else { "normal" });
            decision["keepSingleSec"] = if heavy {
                json!(self.heavy_sec)
            } else if self.current_sec >= seconds as f64 {
                json!(self.current_sec)
            } else {
                json!(seconds)
            };
            decision["verdict"] = json!("splitInvalid");
            if segment_plan_problems(raw, self.split_sec).is_empty() {
                decision["verdict"] = json!("split");
                let segments = serde_json::from_value::<Vec<Segment>>(raw["segments"].clone())
                    .expect("validated segment plan");
                decision["segments"] = json!(segments);
                decision["handoffStates"] = raw["handoffStates"].clone();
            } else if raw.get("segments").is_some() || raw.get("handoffStates").is_some() {
                decision["draft"] = json!({"segments": raw["segments"], "handoffStates": raw["handoffStates"]});
            }
        } else if seconds as f64 > self.current_sec {
            decision["verdict"] = json!("extend");
            decision["extendToSec"] = json!(seconds);
        }
        decision
    }
}
pub fn needs_decision(value: &Value) -> bool {
    matches!(
        value["verdict"].as_str(),
        Some("split" | "splitInvalid" | "extend")
    )
}

pub fn execute<'a>(
    mut call: crate::TextCall,
    skills: impl IntoIterator<Item = &'a crate::FrozenSkillBytes>,
    model: &mut impl crate::TextCompleter,
    context: Option<&CapacityContext>,
) -> Result<crate::optimization::OptimizationResult, crate::OptimizeError> {
    let Some(context) = context else {
        return crate::optimization::execute(call, skills, model);
    };
    let instruction = if context.assess() {
        if call.schema.is_none() {
            call.schema = Some(json!({"type":"object","properties":{}}));
        }
        if let Some(artifacts) = call.schema.as_mut() {
            artifacts["properties"]["capacity"] = schema();
        }
        ESTIMATION_GUIDE
    } else {
        "按已经决定的本段时长写完。若有分段上下文，具体内容以本段草稿为准，保留补充要求中的风格和禁忌。"
    };
    call.messages.push(crate::TextMessage {
        role: "system".into(),
        content: json!(format!(
            "{instruction}\n{}",
            serde_json::to_string(context).expect("capacity context")
        )),
    });
    let mut first = None;
    let mut result = crate::optimization::execute_until(call, skills, model, |reply| {
        if first.is_some() {
            return false;
        }
        let value = serde_json::from_str::<Value>(&reply.content).unwrap_or(Value::Null);
        let verdict = context.verdict(&value["artifacts"]["capacity"]);
        let pause = needs_decision(&verdict);
        first = Some(verdict);
        pause
    })?;
    result.optimization.capacity = first;
    result.optimization.decision_of_task_id = context.decision_of_task_id.clone();
    Ok(result)
}
