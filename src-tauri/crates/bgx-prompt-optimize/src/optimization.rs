use serde_json::{json, Value};

use crate::error::{error_codes, OptimizeError};
use crate::text_port::TextReply;
use crate::text_port::{TextCall, TextCompleter, TextMessage};
use crate::FrozenSkillBytes;

const MAX_MODEL_REQUESTS: u8 = 10;
const REQUEST_LIMIT_KEY: &str = "bgx-max-model-requests";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    ModelStopped,
    RequestLimit,
    InvalidDecision,
    Interrupted(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptimizationResult {
    pub body: String,
    pub reply: TextReply,
    pub passed: Option<bool>,
    pub requests: u8,
    pub request_limit: u8,
    pub stop_reason: StopReason,
}

fn request_limit(skill: &FrozenSkillBytes) -> Result<u8, OptimizeError> {
    crate::skill_material::verify_method_digest(skill)?;
    let parsed = bgx_agent_skills_core::frontmatter::parse_skill_md(skill.body.as_bytes());
    parsed
        .parsed
        .as_ref()
        .and_then(|skill| {
            skill
                .frontmatter
                .metadata_pairs
                .iter()
                .find(|(key, _)| key == REQUEST_LIMIT_KEY)
        })
        .and_then(|(_, value)| parse_request_limit(value))
        .ok_or_else(|| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                "所选 Skill 必须在 metadata 中声明正整数 bgx-max-model-requests",
            )
        })
}

fn parse_request_limit(value: &str) -> Option<u8> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let digits = value.trim_start_matches('0');
    if digits.is_empty() {
        return None;
    }
    Some(
        digits
            .parse::<u8>()
            .unwrap_or(MAX_MODEL_REQUESTS)
            .min(MAX_MODEL_REQUESTS),
    )
}

pub(crate) fn response_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "body": {"type": "string"},
            "passed": {"type": "boolean"},
            "continue": {"type": "boolean"},
            "feedback": {"type": "string"}
        },
        "required": ["body", "passed", "continue", "feedback"]
    })
}

pub(crate) fn response_schema_with_artifacts(artifacts: Option<&Value>) -> Value {
    let mut schema = response_schema();
    if let Some(artifacts) = artifacts {
        schema["properties"]["artifacts"] = artifacts.clone();
    }
    schema
}

/// Executes a frozen optimization request. Each port completion must send at most one request.
pub fn execute<'a>(
    original: TextCall,
    skills: impl IntoIterator<Item = &'a FrozenSkillBytes>,
    completer: &mut impl TextCompleter,
) -> Result<OptimizationResult, OptimizeError> {
    let mut skills = skills.into_iter();
    let request_limit = match skills.next() {
        Some(first) => skills.try_fold(request_limit(first)?, |limit, skill| {
            request_limit(skill).map(|value| value.min(limit))
        })?,
        None => 1,
    };
    let schema = response_schema_with_artifacts(original.schema.as_ref());
    let mut latest: Option<OptimizationResult> = None;
    let mut feedback = String::new();
    for requests in 1..=request_limit {
        let mut messages = original.messages.clone();
        messages.push(TextMessage {
            role: "system".into(),
            content: json!(format!(
                "以上材料定义写作任务和正文。最终回复只能是一个符合下列 schema 的 JSON 对象。body 是完整可用正文，passed 是自评结论，continue 是是否再请求一轮，feedback 是下一轮修改意见。模板里的结构化数据只能放在对应的 artifacts 字段，禁止和 body 并列使用 lines 或 shots。\n{schema}"
            )),
        });
        if let Some(previous) = &latest {
            messages.push(TextMessage {
                role: "user".into(),
                content: json!(json!({
                    "previousBody": previous.body,
                    "previousArtifacts": serde_json::from_str::<Value>(&previous.reply.content).ok().and_then(|reply| reply.get("artifacts").cloned()),
                    "feedback": feedback,
                })
                .to_string()),
            });
        }
        completer.check_cancel()?;
        (original.check_cancel)()?;
        let reply = completer.complete_once(TextCall {
            messages,
            json_mode: true,
            schema: Some(schema.clone()),
            step_label: original.step_label.clone(),
            check_cancel: original.check_cancel,
            image_count_policy: original.image_count_policy,
        });
        (original.check_cancel)()?;
        completer.check_cancel()?;
        let round = reply.and_then(|reply| {
            let value = serde_json::from_str::<Value>(&reply.content).ok();
            let parsed = value.as_ref().and_then(|value| {
                let body = value.get("body")?.as_str()?;
                (!body.trim().is_empty()).then(|| {
                    (
                        body.to_owned(),
                        reply.clone(),
                        value.get("passed").and_then(Value::as_bool),
                        value.get("continue").and_then(Value::as_bool),
                        value
                            .get("feedback")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
            });
            parsed.ok_or_else(|| {
                OptimizeError::new(
                    error_codes::IMAGE_PROMPT_OUTPUT_INVALID,
                    "模型未返回完整提示词正文",
                )
                .with_raw_reply(reply.content)
            })
        });
        let (body, reply, passed, proceed, notes) = match round {
            Ok(round) => round,
            Err(error) => {
                if error.code == error_codes::OPTIMIZE_CANCELLED {
                    return Err(error);
                }
                let Some(mut result) = latest else {
                    return Err(error);
                };
                result.requests = requests;
                result.stop_reason = StopReason::Interrupted(error.code);
                return Ok(result);
            }
        };
        let stop_reason = match proceed {
            Some(false) => StopReason::ModelStopped,
            Some(true) => StopReason::RequestLimit,
            None => StopReason::InvalidDecision,
        };
        let result = OptimizationResult {
            body,
            reply,
            passed,
            requests,
            request_limit,
            stop_reason,
        };
        if proceed != Some(true) || requests == request_limit {
            return Ok(result);
        }
        latest = Some(result);
        feedback = notes;
    }
    unreachable!("request limit is positive and the final round always returns")
}

pub struct OptimizationInput<'a> {
    pub source: &'a str,
    pub instruction: &'a str,
    pub target: Option<(
        &'a crate::prompt_format::Target,
        crate::prompt_format::MediaCounts,
    )>,
    pub skill: Option<&'a FrozenSkillBytes>,
}

impl<'a> OptimizationInput<'a> {
    pub fn into_call(self) -> Result<(TextCall, Option<&'a FrozenSkillBytes>), OptimizeError> {
        let method = self
            .skill
            .map(crate::image_job::compose_selected_method)
            .transpose()?;
        let (target, media) = self.target.unzip();
        Ok((TextCall {
            messages: vec![
                TextMessage {
                    role: "system".into(),
                    content: json!(format!("根据用户要求整理提示词。保留原稿事实、对白、歌词、画面文字和事件时序。素材编号以实际绑定为准。{}",
                        method.map(|method| format!("\n\n{method}")).unwrap_or_default())),
                },
                TextMessage {
                    role: "user".into(),
                    content: json!(json!({
                        "originalPrompt": self.source,
                        "instruction": self.instruction,
                        "target": target,
                        "boundMedia": media
                    }).to_string()),
                },
            ],
            json_mode: false,
            schema: None,
            step_label: "prompt-optimize".into(),
            check_cancel: crate::text_port::no_cancel,
            image_count_policy: crate::text_port::TextImageCountPolicy::ModelCapability,
        }, self.skill))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_port::{no_cancel, TextImageCountPolicy};

    struct Model {
        calls: usize,
        fail_at: Option<usize>,
        stop_at: Option<usize>,
    }

    impl TextCompleter for Model {
        fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
            self.calls += 1;
            assert!(self.calls <= 10);
            assert_eq!(call.messages[0].content, "original");
            if self.calls > 1 {
                let previous: Value =
                    serde_json::from_str(call.messages[2].content.as_str().unwrap()).unwrap();
                assert_eq!(
                    previous["previousBody"],
                    format!("draft {}", self.calls - 1)
                );
                assert_eq!(previous["feedback"], "review references");
            }
            if self.fail_at == Some(self.calls) {
                return Err(OptimizeError::new("TEST_TIMEOUT", "timeout"));
            }
            Ok(TextReply {
                content: json!({
                    "body": format!("draft {}", self.calls),
                    "passed": false,
                    "continue": self.stop_at != Some(self.calls),
                    "feedback": "review references",
                })
                .to_string(),
                finish_reason: None,
                raw_json: None,
            })
        }
    }

    fn skill(limit: &str) -> FrozenSkillBytes {
        let body = format!("---\nname: test\ndescription: Test\nmetadata:\n  bgx-max-model-requests: \"{limit}\"\n---\nReview references.");
        let package_digest =
            bgx_agent_skills_core::digest::package_digest([("SKILL.md", body.as_bytes())]);
        FrozenSkillBytes {
            stable_id: "test".into(),
            package_digest,
            body,
            resources: Default::default(),
        }
    }

    fn call() -> TextCall {
        TextCall {
            messages: vec![TextMessage {
                role: "user".into(),
                content: json!("original"),
            }],
            json_mode: false,
            schema: None,
            step_label: "test".into(),
            check_cancel: no_cancel,
            image_count_policy: TextImageCountPolicy::ModelCapability,
        }
    }

    #[test]
    fn finishes_by_model_decision_or_request_budget_and_preserves_unpassed_body() {
        for (limit, stop_at, expected, reason) in [
            ("99", Some(1), 1, StopReason::ModelStopped),
            ("99", Some(3), 3, StopReason::ModelStopped),
            ("3", None, 3, StopReason::RequestLimit),
            ("99", None, 10, StopReason::RequestLimit),
            (
                "9999999999999999999999999999999",
                None,
                10,
                StopReason::RequestLimit,
            ),
        ] {
            let mut model = Model {
                calls: 0,
                fail_at: None,
                stop_at,
            };
            let result = execute(call(), Some(&skill(limit)), &mut model).unwrap();
            assert_eq!(model.calls, expected);
            assert_eq!(usize::from(result.requests), expected);
            assert_eq!(result.body, format!("draft {expected}"));
            assert_eq!(result.stop_reason, reason);
            assert_eq!(result.passed, Some(false));
        }
    }

    #[test]
    fn a_multi_skill_request_respects_the_smallest_declared_budget() {
        let mut model = Model {
            calls: 0,
            fail_at: None,
            stop_at: None,
        };
        let format = skill("6");
        let content = skill("2");
        let result = execute(call(), [&format, &content], &mut model).unwrap();
        assert_eq!(model.calls, 2);
        assert_eq!(result.body, "draft 2");
        assert_eq!(result.stop_reason, StopReason::RequestLimit);
    }

    #[test]
    fn interruption_delivers_existing_body_but_never_invents_one() {
        let mut model = Model {
            calls: 0,
            fail_at: Some(2),
            stop_at: None,
        };
        let result = execute(call(), Some(&skill("3")), &mut model).unwrap();
        assert_eq!(result.body, "draft 1");
        assert_eq!(result.requests, 2);
        assert_eq!(
            result.stop_reason,
            StopReason::Interrupted("TEST_TIMEOUT".into())
        );

        model.calls = 0;
        model.fail_at = Some(1);
        assert_eq!(
            execute(call(), Some(&skill("3")), &mut model)
                .unwrap_err()
                .code,
            "TEST_TIMEOUT"
        );
    }

    #[test]
    fn invalid_declaration_and_cancellation_stop_before_sending() {
        let mut model = Model {
            calls: 0,
            fail_at: None,
            stop_at: None,
        };
        assert!(execute(call(), Some(&skill("0")), &mut model).is_err());
        let mut cancelled = call();
        cancelled.check_cancel = || Err(crate::text_port::cancelled_error());
        assert_eq!(
            execute(cancelled, None, &mut model).unwrap_err().code,
            error_codes::OPTIMIZE_CANCELLED
        );
        assert_eq!(model.calls, 0);
    }
}
