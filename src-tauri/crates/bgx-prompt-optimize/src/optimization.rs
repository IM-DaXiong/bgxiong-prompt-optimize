use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{error_codes, OptimizeError};
use crate::text_port::TextReply;
use crate::text_port::{TextCall, TextCompleter, TextMessage};
use crate::FrozenSkillBytes;

const MAX_MODEL_REQUESTS: u8 = 10;
const REQUEST_LIMIT_KEY: &str = "bgx-max-model-requests";
const INCOMPLETE_JSON_FEEDBACK: &str =
    "上一轮回复不是完整可解析的 JSON 对象，或缺少非空 body。请按本次 schema 重新提交完整结果，根对象必须完整闭合。";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    ModelStopped,
    RequestLimit,
    InvalidDecision,
    Interrupted,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundRecord {
    pub round: u8,
    pub passed: Option<bool>,
    pub proceed: Option<bool>,
    pub forced_continue: bool,
    pub feedback: String,
    pub body: String,
    pub body_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationHistory {
    pub budget_skill: Option<String>,
    pub min_requests: u8,
    pub request_limit: u8,
    pub requests: u8,
    pub stop_reason: StopReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_of_task_id: Option<String>,
    pub rounds: Vec<RoundRecord>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptimizationResult {
    pub body: String,
    pub reply: TextReply,
    pub optimization: OptimizationHistory,
}

fn budget(skill: &FrozenSkillBytes) -> Result<(u8, u8), OptimizeError> {
    use bgx_agent_skills_core::frontmatter::{parse_skill_md, NodeKind};
    let invalid = || OptimizeError::new(error_codes::INTERNAL_PROMPT_CONFIG, "所选 Skill 的轮数须为带引号的正整数，下限不能超过上限");
    let parsed = parse_skill_md(skill.body.as_bytes()).parsed.ok_or_else(invalid)?;
    let fm = &parsed.frontmatter;
    let NodeKind::Map(entries) = &fm.doc.node(fm.metadata_node().ok_or_else(invalid)?).kind else {
        return Err(invalid());
    };
    let digits = |key: &str| {
        entries.iter().find(|(k, _)| fm.doc.as_str(*k) == Some(key)).map(|(_, v)| {
            fm.doc.as_str(*v).filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .map(|s| s.trim_start_matches('0')).filter(|s| !s.is_empty()).ok_or_else(invalid)
        }).transpose()
    };
    // No declaration means one round, same as passing no budget-owner skill.
    // Only malformed values or min>max stay as configuration errors.
    let high = digits(REQUEST_LIMIT_KEY)?.unwrap_or("1");
    let low = digits("bgx-min-model-requests")?.unwrap_or("1");
    if (low.len(), low) > (high.len(), high) {
        return Err(invalid());
    }
    let capped = |s: &str| s.parse::<u8>().unwrap_or(MAX_MODEL_REQUESTS).min(MAX_MODEL_REQUESTS);
    Ok((capped(low), capped(high)))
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
    // The budget owner comes first. Other participating methods only supply verified material.
    skills: impl IntoIterator<Item = &'a FrozenSkillBytes>,
    completer: &mut impl TextCompleter,
) -> Result<OptimizationResult, OptimizeError> {
    execute_until(original, skills, completer, |_| false)
}

pub fn execute_until<'a>(
    original: TextCall,
    skills: impl IntoIterator<Item = &'a FrozenSkillBytes>,
    completer: &mut impl TextCompleter,
    pause_after: impl FnMut(&TextReply) -> bool,
) -> Result<OptimizationResult, OptimizeError> {
    let schema = response_schema_with_artifacts(original.schema.as_ref());
    execute_rounds(skills, completer, original.check_cancel, |completer, state| {
        let RoundState { round, minimum, limit, previous, feedback } = state;
        let mut messages = original.messages.clone();
        messages.push(TextMessage {
            role: "system".into(),
            content: json!(format!(
                "round={round}, minRounds={minimum}, maxRounds={limit}。以上材料定义写作任务和正文。按本次接口指定的方式提交符合下列 schema 的结果值。body 是完整可用正文，passed 是自评结论，continue 是是否再请求一轮，feedback 是下一轮修改意见。若 schema 声明了 artifacts，模板里的结构化数据只能放在该字段内，禁止和 body 并列使用 lines 或 shots。\n{schema}"
            )),
        });
        if let Some((previous_body, previous_reply)) = previous {
            messages.push(TextMessage {
                role: "user".into(),
                content: json!(json!({
                    "previousBody": previous_body,
                    "previousArtifacts": serde_json::from_str::<Value>(&previous_reply.content).ok().and_then(|reply| reply.get("artifacts").cloned()),
                    "feedback": feedback,
                })
                .to_string()),
            });
        } else if !feedback.is_empty() {
            messages.push(TextMessage {
                role: "user".into(),
                content: json!(json!({ "feedback": feedback }).to_string()),
            });
        }
        completer.complete_once(TextCall {
            messages,
            json_mode: true,
            schema: Some(schema.clone()),
            step_label: original.step_label.clone(),
            check_cancel: original.check_cancel,
            image_count_policy: original.image_count_policy,
        })
    }, pause_after)
}

pub(crate) struct RoundState<'a> {
    pub round: u8,
    pub minimum: u8,
    pub limit: u8,
    pub previous: Option<(&'a str, &'a TextReply)>,
    pub feedback: &'a str,
}

pub(crate) fn execute_rounds<'a, C: TextCompleter>(
    skills: impl IntoIterator<Item = &'a FrozenSkillBytes>,
    completer: &mut C,
    check_cancel: fn() -> Result<(), OptimizeError>,
    mut complete_round: impl FnMut(&mut C, RoundState<'_>) -> Result<TextReply, OptimizeError>,
    mut pause_after: impl FnMut(&TextReply) -> bool,
) -> Result<OptimizationResult, OptimizeError> {
    let mut skills = skills.into_iter();
    let owner = skills.next();
    for skill in owner.into_iter().chain(skills) {
        crate::skill_material::verify_method_digest(skill)?;
    }
    let (min_requests, request_limit) = owner.map(budget).transpose()?.unwrap_or((1, 1));
    let mut history = OptimizationHistory {
        budget_skill: owner.map(|skill| skill.stable_id.clone()),
        min_requests, request_limit, requests: 0, stop_reason: StopReason::ModelStopped,
        error_code: None, capacity: None, decision_of_task_id: None, rounds: Vec::new(),
    };
    let mut latest: Option<(String, TextReply)> = None;
    let mut feedback = String::new();
    for requests in 1..=request_limit {
        completer.check_cancel()?;
        check_cancel()?;
        completer.round_started_with_bounds(requests, min_requests, request_limit)?;
        history.requests = requests;
        let reply = complete_round(completer, RoundState {
            round: requests,
            minimum: min_requests,
            limit: request_limit,
            previous: latest.as_ref().map(|(body, reply)| (body.as_str(), reply)),
            feedback: &feedback,
        });
        check_cancel()?;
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
                // A malformed first draft is not a finished optimize. Use the remaining
                // declared rounds instead of inventing a body or closing the JSON.
                if latest.is_none()
                    && error.code == error_codes::IMAGE_PROMPT_OUTPUT_INVALID
                    && requests < request_limit
                {
                    feedback = INCOMPLETE_JSON_FEEDBACK.to_owned();
                    continue;
                }
                let Some((body, reply)) = latest else {
                    return Err(error);
                };
                history.stop_reason = StopReason::Interrupted;
                history.error_code = Some(error.code);
                return Ok(OptimizationResult { body, reply, optimization: history });
            }
        };
        let paused = pause_after(&reply);
        let forced_continue = !paused && requests < min_requests && proceed != Some(true);
        let end = body.floor_char_boundary(16 * 1024);
        history.rounds.push(RoundRecord {
            round: requests, passed, proceed, forced_continue, feedback: notes.clone(),
            body: body[..end].to_owned(), body_truncated: end < body.len(),
        });
        if paused || (!forced_continue && proceed != Some(true)) || requests == request_limit {
            history.stop_reason = match (paused, proceed) {
                (true, _) => StopReason::Paused,
                (_, Some(true)) => StopReason::RequestLimit,
                (_, Some(false)) => StopReason::ModelStopped,
                (_, None) => StopReason::InvalidDecision,
            };
            return Ok(OptimizationResult { body, reply, optimization: history });
        }
        latest = Some((body, reply));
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
                    content: json!("根据用户要求整理提示词。保留原稿事实、对白、歌词、画面文字和事件时序。素材编号以实际绑定为准。selectedMethod 中的写作及输出格式要求仅用于编写 body。整个优化结果遵循本次接口的提交要求。"),
                },
                TextMessage {
                    role: "user".into(),
                    content: json!(json!({
                        "originalPrompt": self.source,
                        "selectedMethod": method,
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

    fn with_min(minimum: &str, max: &str) -> FrozenSkillBytes {
        let mut method = skill(max);
        method.body = method.body.replace("metadata:", &format!("metadata:\n  bgx-min-model-requests: {minimum}"));
        method.package_digest = bgx_agent_skills_core::digest::package_digest([("SKILL.md", method.body.as_bytes())]);
        method
    }

    #[test]
    fn minimum_pause_and_cancel_are_observable_per_round() {
        struct Replies { calls: u8, decision: Option<bool>, cancel_after: u8 }
        impl TextCompleter for Replies {
            fn check_cancel(&self) -> Result<(), OptimizeError> {
                if self.calls == self.cancel_after { return Err(crate::text_port::cancelled_error()); }
                Ok(())
            }
            fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
                self.calls += 1;
                assert!(call.messages[1].content.as_str().unwrap()
                    .contains(&format!("round={}, minRounds=3, maxRounds=6", self.calls)));
                let mut value = json!({"body": "侠".repeat(6000), "passed":true});
                if let Some(decision) = self.decision { value["continue"] = json!(decision); }
                Ok(TextReply { content:value.to_string(), finish_reason:None, raw_json:None })
            }
        }
        let content = with_min("\"3\"", "6");
        let format = skill("3");
        for decision in [Some(false), None] {
            let mut replies = Replies { calls:0, decision, cancel_after:99 };
            let result = execute(call(), [&content, &format], &mut replies).unwrap();
            let rows = &result.optimization.rounds;
            assert_eq!(rows.iter().map(|r| r.forced_continue).collect::<Vec<_>>(), [true,true,false]);
            assert!(rows.iter().all(|r| r.body_truncated && r.body.len() <= 16384));
            assert_eq!(result.body.len(), 18000);
            replies.calls = 0;
            let paused = execute_until(call(), [&content], &mut replies, |_| true).unwrap();
            assert_eq!(paused.optimization.stop_reason, StopReason::Paused);
            assert_eq!(replies.calls, 1);
            assert!(!paused.optimization.rounds[0].forced_continue);
            replies.calls = 0;
            replies.cancel_after = 1;
            assert_eq!(execute(call(), [&content], &mut replies).unwrap_err().code, error_codes::OPTIMIZE_CANCELLED);
        }
        for invalid in ["0", "3", "\"7\"", "\"1.5\""] {
            assert!(budget(&with_min(invalid, "6")).is_err());
        }
    }

    #[test]
    fn missing_round_declaration_defaults_to_one_round() {
        let body = "---\nname: test\ndescription: Test\nmetadata:\n  version: \"1\"\n---\nNo budget keys.";
        let package_digest =
            bgx_agent_skills_core::digest::package_digest([("SKILL.md", body.as_bytes())]);
        let skill = FrozenSkillBytes {
            stable_id: "test".into(),
            package_digest,
            body: body.into(),
            resources: Default::default(),
        };
        assert_eq!(budget(&skill).unwrap(), (1, 1));
        assert_eq!(budget(&self::skill("3")).unwrap(), (1, 3));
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
            assert_eq!(usize::from(result.optimization.requests), expected);
            assert_eq!(result.body, format!("draft {expected}"));
            assert_eq!(result.optimization.stop_reason, reason);
            assert_eq!(result.optimization.rounds.last().unwrap().passed, Some(false));
        }
    }

    #[test]
    fn content_method_controls_the_budget() {
        let mut model = Model {
            calls: 0,
            fail_at: None,
            stop_at: None,
        };
        let format = skill("6");
        let content = skill("2");
        let result = execute(call(), [&content, &format], &mut model).unwrap();
        assert_eq!(model.calls, 2);
        assert_eq!(result.body, "draft 2");
        assert_eq!(result.optimization.stop_reason, StopReason::RequestLimit);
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
        assert_eq!(result.optimization.rounds.len(), 1);
        assert_eq!(result.optimization.error_code.as_deref(), Some("TEST_TIMEOUT"));
        assert_eq!(result.optimization.requests, 2);
        assert_eq!(
            result.optimization.stop_reason,
            StopReason::Interrupted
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

    #[test]
    fn incomplete_json_uses_remaining_rounds_and_never_invents_a_body() {
        struct Replies { calls: usize, fail_until: usize }
        impl TextCompleter for Replies {
            fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
                self.calls += 1;
                if self.calls > 1 {
                    let previous: Value = serde_json::from_str(
                        call.messages.last().unwrap().content.as_str().unwrap(),
                    ).unwrap();
                    assert_eq!(previous["feedback"], INCOMPLETE_JSON_FEEDBACK);
                    assert!(previous.get("previousBody").is_none());
                }
                let content = if self.calls <= self.fail_until {
                    // Same shape as the 2026-12-20 video optimize reply: valid fields, missing root '}'.
                    let mut raw = r#"{"body":"完整正文","passed":false,"continue":true,"feedback":"再核一轮","artifacts":{"capacity":{"handoffStates":["末态"]}}}"#.to_owned();
                    raw.pop();
                    raw
                } else {
                    json!({
                        "body": "完整正文",
                        "passed": true,
                        "continue": false,
                        "feedback": "",
                    }).to_string()
                };
                Ok(TextReply { content, finish_reason: Some("stop".into()), raw_json: None })
            }
        }

        let mut recovered = Replies { calls: 0, fail_until: 1 };
        let result = execute(call(), Some(&skill("3")), &mut recovered).unwrap();
        assert_eq!(recovered.calls, 2);
        assert_eq!(result.body, "完整正文");
        assert_eq!(result.optimization.requests, 2);

        let mut exhausted = Replies { calls: 0, fail_until: 3 };
        let err = execute(call(), Some(&skill("3")), &mut exhausted).unwrap_err();
        assert_eq!(exhausted.calls, 3);
        assert_eq!(err.code, error_codes::IMAGE_PROMPT_OUTPUT_INVALID);
        let raw = err.raw_reply.as_deref().expect("invalid reply is preserved");
        assert!(serde_json::from_str::<Value>(raw).is_err());

        let mut single = Replies { calls: 0, fail_until: 1 };
        assert_eq!(
            execute(call(), Some(&skill("1")), &mut single).unwrap_err().code,
            error_codes::IMAGE_PROMPT_OUTPUT_INVALID
        );
        assert_eq!(single.calls, 1);
    }
}
