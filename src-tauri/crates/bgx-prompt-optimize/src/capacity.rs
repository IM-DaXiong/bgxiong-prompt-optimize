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
            if let (Ok(segments), Ok(states)) = (
                serde_json::from_value::<Vec<Segment>>(raw["segments"].clone()),
                serde_json::from_value::<Vec<String>>(raw["handoffStates"].clone()),
            ) {
                if (2..=8).contains(&segments.len())
                    && states.len() == segments.len() + 1
                    && states.iter().all(|s| !s.trim().is_empty())
                    && segments.iter().all(|s| {
                        !s.title.trim().is_empty()
                            && !s.beats.trim().is_empty()
                            && (1..=self.split_sec).contains(&s.duration_sec)
                    })
                {
                    decision["verdict"] = json!("split");
                    decision["segments"] = json!(segments);
                    decision["handoffStates"] = json!(states);
                }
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
