use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::capacity::{CapacityContext, ESTIMATION_GUIDE};
use crate::template::{parse_declaration, render_request, unpack_rules, Encoding, FrozenRuleSet, PartDecl};
use crate::{error_codes, FrozenSkillBytes, OptimizeError, TextCall, TextCompleter, TextMessage, TextReply};

pub const ROUND_TEMPLATE: &str = "video-optimize-round";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    share_identical_draft: bool,
    output_token_budget: Option<u32>,
}

pub(super) struct RoundCompleter<'a, C> {
    model: &'a mut C,
    template: FrozenRuleSet,
    context: Value,
    policy: Policy,
    capacity_instruction: &'static str,
    round: u8,
    limit: u8,
    previous: Option<Value>,
}

fn invalid(detail: impl std::fmt::Display) -> OptimizeError {
    OptimizeError::new(error_codes::INTERNAL_PROMPT_CONFIG, format!("{ROUND_TEMPLATE}: {detail}"))
}

impl<'a, C: TextCompleter> RoundCompleter<'a, C> {
    pub(super) fn new(
        model: &'a mut C,
        material: &FrozenSkillBytes,
        mut content: Option<Value>,
        mut expression: Value,
        capacity: Option<&CapacityContext>,
    ) -> Result<Self, OptimizeError> {
        let template = unpack_rules(material)?;
        let frozen_file = |name: &str| template.files.get(&format!("{ROUND_TEMPLATE}/{name}"))
            .ok_or_else(|| invalid(format!("missing {name}")));
        let policy: Policy = serde_json::from_str(frozen_file("policy.json")?).map_err(invalid)?;
        if policy.output_token_budget == Some(0) {
            return Err(invalid("outputTokenBudget must be positive"));
        }
        let declaration = parse_declaration(frozen_file("request.json")?)?;
        let slots = declaration.messages.iter()
            .filter(|message| !matches!(message.id.as_str(), "policy" | "content-method"))
            .flat_map(|message| &message.parts)
            .filter(|part| matches!(part, PartDecl::Input {name, encoding: Encoding::Json}
                if name == "outputContract"))
            .count();
        if slots != 1 {
            return Err(invalid("declare one shared outputContract JSON slot"));
        }
        if policy.share_identical_draft {
            if let Some(content) = &mut content {
                if let Some(draft) = content["currentDraft"].as_str().map(str::to_owned) {
                    if expression["sourceText"].as_str() == Some(draft.as_str()) {
                        if let Some(expression) = expression.as_object_mut() {
                            expression.remove("sourceText");
                        }
                    }
                    if let Some(source) = content["frozenSource"].as_object_mut() {
                        if source.get("originalText").and_then(Value::as_str) == Some(draft.as_str()) {
                            source.remove("originalText");
                        }
                    }
                }
            }
        }
        let capacity_instruction = match capacity {
            Some(value) if value.assess() => ESTIMATION_GUIDE,
            Some(_) => "按已经决定的本段时长写完。若有分段上下文，具体内容以本段草稿为准，保留补充要求中的风格和禁忌。",
            None => "",
        };
        Ok(Self {
            model, template, context: json!({"contentContext": content, "expressionContext": expression, "capacity": capacity}),
            policy, capacity_instruction, round: 0, limit: 0, previous: None,
        })
    }
}

impl<C: TextCompleter> TextCompleter for RoundCompleter<'_, C> {
    fn check_cancel(&self) -> Result<(), OptimizeError> {
        self.model.check_cancel()
    }

    fn round_started(&mut self, round: u8, limit: u8) -> Result<(), OptimizeError> {
        self.round = round;
        self.limit = limit;
        self.model.round_started(round, limit)
    }

    fn complete(&mut self, mut call: TextCall) -> Result<TextReply, OptimizeError> {
        let schema = call.schema.as_ref().ok_or_else(|| invalid("round output contract absent"))?;
        let inputs = BTreeMap::from([
            ("taskContext".into(), self.context.clone()),
            ("outputContract".into(), schema.clone()),
            ("capacityInstruction".into(), json!(format!("\n{}\n", self.capacity_instruction))),
            ("roundState".into(), json!({"round": self.round, "maxRounds": self.limit})),
            ("previousRound".into(), json!(self.previous.as_ref().map(|value| format!("\n{value}")).unwrap_or_default())),
        ]);
        let with_content = !self.context["contentContext"].is_null();
        call.messages = render_request(&self.template, ROUND_TEMPLATE, &inputs)?.into_iter()
            .filter(|message| message.id != "policy" && (message.id != "content-method" || with_content))
            .map(|message| TextMessage { role: message.role, content: json!(message.content) })
            .collect();
        let reply = self.model.complete_configured_round(call, self.policy.output_token_budget)?;
        self.previous = serde_json::from_str::<Value>(&reply.content).ok().map(|value| json!({
            "previousBody": value["body"], "previousArtifacts": value["artifacts"], "feedback": value["feedback"],
        }));
        Ok(reply)
    }
}
