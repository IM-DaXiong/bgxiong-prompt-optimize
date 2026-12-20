use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::capacity::{CapacityContext, ESTIMATION_GUIDE};
use crate::template::{parse_declaration, render_request, unpack_rules, Encoding, FrozenRuleSet, PartDecl};
use crate::text_port::OutputRoundOptions;
use crate::{error_codes, FrozenSkillBytes, OptimizeError, TextCall, TextCompleter, TextMessage, TextReply};

pub const ROUND_TEMPLATE: &str = "video-optimize-round-v3";
pub const V2_ROUND_TEMPLATE: &str = "video-optimize-round-v2";
pub const LEGACY_ROUND_TEMPLATE: &str = "video-optimize-round";
pub const REWRITE_TEMPLATE: &str = "video-rewrite-round";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    // Old frozen requests defined these exact aliases in the runtime.
    share_identical_draft: Option<bool>,
    #[serde(default)]
    equivalent_text_fields: Vec<EquivalentTextFields>,
    messages_when_present: Option<BTreeMap<String, PresentInput>>,
    adapter_effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresentInput {
    input: String,
    pointer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EquivalentTextFields {
    canonical: String,
    aliases: Vec<String>,
}

pub(super) struct RoundCompleter<'a, C> {
    model: &'a mut C,
    task: &'static str,
    template: FrozenRuleSet,
    context: Value,
    policy: Policy,
    capacity_instruction: &'static str,
    round: u8,
    minimum: u8,
    limit: u8,
    previous: Option<Value>,
}

fn invalid(detail: impl std::fmt::Display) -> OptimizeError {
    OptimizeError::new(error_codes::INTERNAL_PROMPT_CONFIG, format!("{ROUND_TEMPLATE}: {detail}"))
}

fn remove_equivalent_text(context: &mut Value, policy: &Policy) -> Result<(), OptimizeError> {
    let legacy_rules;
    let rules = match policy.share_identical_draft {
        Some(true) if policy.equivalent_text_fields.is_empty() => {
            legacy_rules = [EquivalentTextFields {
                canonical: "/contentContext/currentDraft".into(),
                aliases: vec![
                    "/expressionContext/sourceText".into(),
                    "/contentContext/frozenSource/originalText".into(),
                ],
            }];
            legacy_rules.as_slice()
        }
        Some(_) if !policy.equivalent_text_fields.is_empty() => {
            return Err(invalid("declare either equivalentTextFields or shareIdenticalDraft"));
        }
        _ => &policy.equivalent_text_fields,
    };
    let mut paths = BTreeSet::new();
    for path in rules.iter().flat_map(|rule| std::iter::once(&rule.canonical).chain(&rule.aliases)) {
        if !path.starts_with('/') || path.split('/').skip(1).any(str::is_empty)
            || path.as_bytes().iter().enumerate().any(|(index, byte)| {
                *byte == b'~' && !matches!(path.as_bytes().get(index + 1), Some(b'0' | b'1'))
            })
            || !paths.insert(path)
        {
            return Err(invalid(format!("invalid or repeated equivalentTextFields path {path}")));
        }
    }
    for rule in rules {
        let Some(canonical) = context.pointer(&rule.canonical).and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        for alias in &rule.aliases {
            if context.pointer(alias).and_then(Value::as_str) == Some(canonical.as_str()) {
                let (parent, name) = alias.rsplit_once('/').expect("validated JSON pointer");
                let object = context.pointer_mut(parent).and_then(Value::as_object_mut)
                    .ok_or_else(|| invalid(format!("alias {alias} must name an object field")))?;
                object.remove(&name.replace("~1", "/").replace("~0", "~"));
            }
        }
    }
    Ok(())
}

impl<'a, C: TextCompleter> RoundCompleter<'a, C> {
    pub(super) fn new(
        model: &'a mut C,
        task: &'static str,
        material: &FrozenSkillBytes,
        content: Option<Value>,
        expression: Value,
        capacity: Option<&CapacityContext>,
    ) -> Result<Self, OptimizeError> {
        let template = unpack_rules(material)?;
        let frozen_file = |name: &str| template.files.get(&format!("{task}/{name}"))
            .ok_or_else(|| invalid(format!("missing {name}")));
        let policy: Policy = serde_json::from_str(frozen_file("policy.json")?).map_err(invalid)?;
        if policy.adapter_effort.as_deref().is_some_and(|effort| effort.trim().is_empty()) {
            return Err(invalid("adapterEffort must be nonempty"));
        }
        let declaration = parse_declaration(frozen_file("request.json")?)?;
        let mut slots = declaration.messages.iter().flat_map(|message| {
            message.parts.iter().filter_map(move |part| match part {
                PartDecl::Input { name, encoding: Encoding::Json } if name == "outputContract" => Some(message.id.as_str()),
                _ => None,
            })
        });
        let guarded = |id: &str| match &policy.messages_when_present {
            Some(rules) => rules.contains_key(id),
            None => id == "content-method",
        };
        if !slots.next().is_some_and(|id| id != "policy" && !guarded(id)) || slots.next().is_some() {
            return Err(invalid("declare one shared outputContract JSON slot"));
        }
        if let Some(rules) = &policy.messages_when_present {
            for (id, rule) in rules {
                if id == "policy" || !declaration.messages.iter().any(|message| message.id == *id)
                    || !matches!(rule.input.as_str(), "taskContext" | "outputContract")
                    || !rule.pointer.starts_with('/')
                {
                    return Err(invalid(format!("invalid messagesWhenPresent entry {id}")));
                }
            }
        }
        let mut context = json!({"contentContext": content, "expressionContext": expression, "capacity": capacity});
        remove_equivalent_text(&mut context, &policy)?;
        // Older frozen rules have no line-reference convention.
        if task == ROUND_TEMPLATE && template.files.keys().any(|path|
            path == &format!("{task}/content.zh.md") || path == &format!("{task}/content.en.md")
        ) {
            super::single_body::share_draft_lines(&mut context);
        }
        // Keep the input available for old frozen templates that name this slot.
        let capacity_instruction = match capacity {
            Some(value) if value.assess() => ESTIMATION_GUIDE,
            Some(_) => "按已经决定的本段时长写完。若有分段上下文，具体内容以本段草稿为准，保留补充要求中的风格和禁忌。",
            None => "",
        };
        Ok(Self {
            model, task, template, context,
            policy, capacity_instruction, round: 0, minimum: 0, limit: 0, previous: None,
        })
    }
}

impl<C: TextCompleter> TextCompleter for RoundCompleter<'_, C> {
    fn check_cancel(&self) -> Result<(), OptimizeError> {
        self.model.check_cancel()
    }

    fn round_started_with_bounds(&mut self, round: u8, minimum: u8, limit: u8) -> Result<(), OptimizeError> {
        self.round = round;
        self.minimum = minimum;
        self.limit = limit;
        self.model.round_started_with_bounds(round, minimum, limit)
    }

    fn complete(&mut self, mut call: TextCall) -> Result<TextReply, OptimizeError> {
        let schema = call.schema.as_ref().ok_or_else(|| invalid("round output contract absent"))?;
        let round_state = if self.task == LEGACY_ROUND_TEMPLATE {
            json!({"round": self.round, "maxRounds": self.limit})
        } else {
            json!({"round": self.round, "minRounds": self.minimum, "maxRounds": self.limit})
        };
        let inputs = BTreeMap::from([
            ("taskContext".into(), self.context.clone()),
            ("outputContract".into(), schema.clone()),
            ("capacityInstruction".into(), json!(format!("\n{}\n", self.capacity_instruction))),
            ("roundState".into(), round_state),
            ("previousRound".into(), json!(self.previous.as_ref().map(|value| format!("\n{value}")).unwrap_or_default())),
        ]);
        call.messages = render_request(&self.template, self.task, &inputs)?.into_iter()
            .filter(|message| {
                if message.id == "policy" {
                    return false;
                }
                match &self.policy.messages_when_present {
                    Some(rules) => rules.get(&message.id).is_none_or(|rule| {
                        inputs[&rule.input].pointer(&rule.pointer).is_some_and(|value| !value.is_null())
                    }),
                    None => message.id != "content-method" || !self.context["contentContext"].is_null(),
                }
            })
            .map(|message| TextMessage { role: message.role, content: json!(message.content) })
            .collect();
        let reply = if self.task == LEGACY_ROUND_TEMPLATE {
            self.model.complete_once(call)?
        } else {
            self.model.complete_external_round(call, OutputRoundOptions {
                adapter_effort: self.policy.adapter_effort.as_deref(),
            })?
        };
        if self.task == ROUND_TEMPLATE {
            // Raw provider evidence was already captured by the host. Only
            // the optimizer's local view may discard unreadable auxiliaries.
            if matches!(reply.finish_reason.as_deref(), Some("stop" | "end_turn"))
                && serde_json::from_str::<Value>(&reply.content).is_err()
            {
                if let Some(body) = super::single_body::first_body(&reply.content) {
                    self.previous = Some(json!({"previousBody":body}));
                    return Ok(TextReply { content: json!({"body":body}).to_string(), ..reply });
                }
            }
            self.previous = serde_json::from_str::<Value>(&reply.content).ok()
                .and_then(|value| value["body"].as_str().filter(|b| !b.trim().is_empty())
                    .map(|body| json!({"previousBody":body})));
            return Ok(reply);
        }
        self.previous = match serde_json::from_str::<Value>(&reply.content) {
            Ok(value) => Some(json!({
                "previousBody": value["body"], "previousArtifacts": value["artifacts"], "feedback": value["feedback"],
            })),
            Err(_) => Some(json!({
                "feedback": "上一轮回复不是完整可解析的 JSON 对象，或缺少非空 body。请按本次 schema 重新提交完整结果，根对象必须完整闭合。",
            })),
        };
        Ok(reply)
    }
}

pub fn run_video_rewrite(
    input: crate::optimization::OptimizationInput<'_>,
    rules: &FrozenSkillBytes,
    automatic: bool,
    video: Option<(&CapacityContext, &str)>,
    model: &mut impl TextCompleter,
) -> Result<crate::optimization::OptimizationResult, OptimizeError> {
    let method = input.skill.map(super::single_body::rewrite_method).transpose()?;
    let (target, media) = input.target.unzip();
    let expression = json!({
        "sourceText": input.source,
        "selectedMethod": method,
        "instruction": input.instruction,
        "automaticGeneration": automatic,
        "target": target,
        "boundMedia": media,
        "completePrompt": video.filter(|(capacity, _)| capacity.assess()).map(|(_, prompt)| prompt),
    });
    let capacity = video.map(|(capacity, _)| capacity);
    let mut model = RoundCompleter::new(model, REWRITE_TEMPLATE, rules, None, expression, capacity)?;
    crate::capacity::execute(
        TextCall {
            messages: Vec::new(),
            json_mode: true,
            schema: None,
            step_label: "prompt-optimize".into(),
            check_cancel: crate::text_port::no_cancel,
            image_count_policy: crate::TextImageCountPolicy::ModelCapability,
        },
        input.skill,
        &mut model,
        capacity,
    )
}

#[test]
fn canvas_rewrite_uses_only_verified_body_and_cites() {
    let mut skill = FrozenSkillBytes {
        stable_id: "builtin:test".into(),
        package_digest: String::new(),
        body: "legacy instructions".into(),
        resources: BTreeMap::from([
            ("references/video-body.md".into(), b"shot rules".to_vec()),
            ("references/video-cites.json".into(), br#"{"schemaVersion":1,"profile":"test@1","templates":{"image":"<Picture {n}>"},"imageIncludesFrames":false}"#.to_vec()),
            ("references/base-en.txt".into(), b"legacy duplicate".to_vec()),
        ]),
    };
    let digest = |s: &FrozenSkillBytes| bgx_agent_skills_core::digest::package_digest(
        std::iter::once(("SKILL.md", s.body.as_bytes()))
            .chain(s.resources.iter().map(|(k, v)| (k.as_str(), v.as_slice()))),
    );
    skill.package_digest = digest(&skill);
    let method = super::single_body::rewrite_method(&skill).unwrap();
    assert_eq!(method.matches("shot rules").count(), 1);
    assert!(method.contains("<Picture {n}>"));
    assert!(!method.contains("legacy"));
    skill.stable_id = "user:test".into();
    assert!(super::single_body::rewrite_method(&skill).unwrap().contains("legacy duplicate"));
    skill.stable_id = "builtin:test".into();
    skill.resources.remove("references/base-en.txt");
    assert!(super::single_body::rewrite_method(&skill).is_err());
    skill.resources.remove("references/video-body.md");
    skill.package_digest = digest(&skill);
    assert!(super::single_body::rewrite_method(&skill).is_err());
}
