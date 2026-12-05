//! Synchronous `run_image` and `run_literary`.

use serde_json::{json, Value};

use crate::error::{error_codes, OptimizeError};
use crate::image_job::{
    assemble_legacy_messages, load_template, task_context, AssembleVisionFacts,
    ImageOptimizeRequest, ImageOptimizeResult, ImageRoundTemplate, VisionChannel,
};
use crate::text_port::{TextCall, TextCompleter, TextMessage};
use crate::vision::{
    cap_optional_channel, decide, encode_image_bytes_for_llm, encode_original_image_bytes,
    reject_if_over_submitted_cap, VisionAttachDecision, VisionInputCaps, VISION_SKIP_NO_CANDIDATES,
    VISION_SKIP_NONE, VISION_SKIP_NO_VISION,
};

const IMAGE_STEP: &str = "image-prompt-optimize";

pub fn is_provider_output_truncated(reason: Option<&str>) -> bool {
    match reason.map(str::trim).filter(|s| !s.is_empty()) {
        Some(fr) => {
            let lower = fr.to_ascii_lowercase();
            lower == "length"
                || lower == "max_tokens"
                || lower == "max_output_tokens"
                || lower == "output_truncated"
        }
        None => false,
    }
}

pub(crate) fn splice_last_user_image_parts(
    mut messages: Vec<TextMessage>,
    data_urls: &[String],
) -> Result<Vec<TextMessage>, OptimizeError> {
    if data_urls.is_empty() {
        return Ok(messages);
    }
    let last_user_idx = messages
        .iter()
        .rposition(|m| m.role.eq_ignore_ascii_case("user"))
        .ok_or_else(|| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                "prompt_optimize_vision: no user message to attach images",
            )
        })?;
    let text = match &messages[last_user_idx].content {
        Value::String(s) => s.clone(),
        other => other
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| other.to_string()),
    };
    let mut parts = vec![json!({"type": "text", "text": text})];
    for url in data_urls {
        let u = url.trim();
        if u.is_empty() {
            continue;
        }
        parts.push(json!({
            "type": "image_url",
            "image_url": {"url": u, "detail": "high"}
        }));
    }
    messages[last_user_idx].content = Value::Array(parts);
    Ok(messages)
}

struct PreparedVision {
    data_urls: Vec<String>,
    attached_image_count: u32,
    vision_truncated: bool,
    vision_skip_reason: String,
    attached_order: Vec<Value>,
    images_read: bool,
}

fn prepare_vision(request: &ImageOptimizeRequest) -> Result<PreparedVision, OptimizeError> {
    let count = u32::try_from(request.images.len()).map_err(|_| {
        OptimizeError::new(
            "IMAGE_PROMPT_REFERENCE_COUNT_INVALID",
            "IMAGE_PROMPT_REFERENCE_COUNT_INVALID",
        )
    })?;
    match request.channel {
        VisionChannel::ReferenceOnly => {
            reject_if_over_submitted_cap(request.reference_image_count)?;
            Ok(PreparedVision {
                data_urls: Vec::new(),
                attached_image_count: 0,
                vision_truncated: false,
                vision_skip_reason: VISION_SKIP_NONE.into(),
                attached_order: Vec::new(),
                images_read: false,
            })
        }
        VisionChannel::AsSubmitted => {
            reject_if_over_submitted_cap(count)?;
            let mut data_urls = Vec::new();
            let mut attached_order = Vec::new();
            for image in &request.images {
                let encoded = encode_original_image_bytes(&image.bytes)?;
                data_urls.push(encoded.data_url);
                attached_order.push(Value::from(image.declared_order));
            }
            Ok(PreparedVision {
                attached_image_count: count,
                vision_truncated: false,
                vision_skip_reason: VISION_SKIP_NONE.into(),
                attached_order,
                images_read: count > 0,
                data_urls,
            })
        }
        VisionChannel::Optional => {
            let (capped, truncated_ipc) = cap_optional_channel(request.images.clone());
            let take = u32::try_from(capped.len()).map_err(|_| {
                OptimizeError::new(
                    "IMAGE_PROMPT_REFERENCE_COUNT_INVALID",
                    "IMAGE_PROMPT_REFERENCE_COUNT_INVALID",
                )
            })?;
            if take == 0 {
                return Ok(PreparedVision {
                    data_urls: Vec::new(),
                    attached_image_count: 0,
                    vision_truncated: false,
                    vision_skip_reason: VISION_SKIP_NO_CANDIDATES.into(),
                    attached_order: Vec::new(),
                    images_read: false,
                });
            }
            let caps = VisionInputCaps::from(&request.text_vision);
            match decide(&caps, take) {
                VisionAttachDecision::TextOnly => Ok(PreparedVision {
                    data_urls: Vec::new(),
                    attached_image_count: 0,
                    vision_truncated: truncated_ipc,
                    vision_skip_reason: VISION_SKIP_NO_VISION.into(),
                    attached_order: Vec::new(),
                    images_read: false,
                }),
                VisionAttachDecision::Attach {
                    take: attach,
                    truncated,
                } => {
                    let mut data_urls = Vec::new();
                    let mut attached_order = Vec::new();
                    for image in capped.iter().take(attach as usize) {
                        let encoded = encode_image_bytes_for_llm(&image.bytes)?;
                        data_urls.push(encoded.data_url);
                        attached_order.push(Value::from(image.declared_order));
                    }
                    Ok(PreparedVision {
                        attached_image_count: attach,
                        vision_truncated: truncated || truncated_ipc,
                        vision_skip_reason: VISION_SKIP_NONE.into(),
                        attached_order,
                        images_read: attach > 0,
                        data_urls,
                    })
                }
            }
        }
    }
}

pub fn run_image<C: TextCompleter>(
    request: ImageOptimizeRequest,
    completer: &mut C,
) -> Result<ImageOptimizeResult, OptimizeError> {
    let snapshot = load_template(&request)?;
    let round_template = ImageRoundTemplate::read(&snapshot)?;
    let prepared = prepare_vision(&request)?;
    let facts = AssembleVisionFacts {
        attached_image_count: prepared.attached_image_count,
        attached_image_order: prepared.attached_order.clone(),
        images_read: prepared.images_read,
    };
    let context = task_context(&request, &facts)?;
    let step_label = if request.task_id.is_empty() { IMAGE_STEP } else { &request.task_id };
    let check_cancel = crate::text_port::no_cancel;
    let build_call = |messages, schema| -> Result<TextCall, OptimizeError> {
        Ok(TextCall {
            messages: splice_last_user_image_parts(messages, &prepared.data_urls)?,
            schema,
            json_mode: true,
            step_label: step_label.to_owned(),
            check_cancel,
            image_count_policy: crate::text_port::TextImageCountPolicy::from_vision_channel(request.channel),
        })
    };
    let result = match round_template {
        Some(round) => crate::optimization::execute_rounds(
            request.method.as_ref(), completer, check_cancel,
            |completer, state| {
                let messages = round.render(&snapshot, &context, state)?;
                let call = build_call(messages, Some(round.schema().clone()))?;
                completer.complete_external_round(call, round.options())
            },
            |_| false,
        ),
        None => crate::optimization::execute(
            build_call(assemble_legacy_messages(&snapshot, context)?, None)?,
            request.method.as_ref(), completer,
        ),
    }?;
    let reply = result.reply;
    Ok(ImageOptimizeResult {
        optimization: result.optimization,
        optimized_prompt: result.body,
        raw_reply: reply.content,
        output_incomplete: is_provider_output_truncated(reply.finish_reason.as_deref()),
        finish_reason: reply.finish_reason,
        attached_image_count: prepared.attached_image_count,
        vision_truncated: prepared.vision_truncated,
        vision_skip_reason: prepared.vision_skip_reason,
        input_mode: if prepared.attached_image_count > 0 { "vision".into() } else { "text".into() },
    })
}

pub use crate::literary_job::run_literary;
pub use crate::video_job::run_video_expression;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_job::tests::authored_files;
    use crate::image_job::{SubmittedImage, TextVisionCaps, VisionChannel, IMAGE_PROMPT_TASK, LEGACY_IMAGE_PROMPT_TASK, POLICY_FILE};
    use crate::template::{freeze_from_files, pack_rules, Language};
    use crate::text_port::{cancelled_error, no_cancel, OutputRoundOptions, TextReply};
    use crate::vision::{MAX_IPC_RELS, VISION_SKIP_NO_VISION};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let img: image::ImageBuffer<image::Rgb<u8>, Vec<u8>> =
            image::ImageBuffer::from_fn(w, h, |_, _| image::Rgb([7u8, 8, 9]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn base_request() -> ImageOptimizeRequest {
        let snapshot =
            freeze_from_files(Language::Zh, &[IMAGE_PROMPT_TASK], &authored_files()).unwrap();
        ImageOptimizeRequest {
            task_id: "job-1".into(),
            user_text: "把人物换成红衣".into(),
            method: None,
            template: pack_rules(&snapshot).unwrap(),
            language: "zh".into(),
            reference_image_count: 0,
            images: Vec::new(),
            text_vision: TextVisionCaps {
                supports_vision: true,
            },
            channel: VisionChannel::AsSubmitted,
        }
    }

    struct ScriptCompleter {
        called: AtomicBool,
        reply: Result<TextReply, OptimizeError>,
        saw_images: AtomicBool,
        hook: fn() -> Result<(), OptimizeError>,
    }

    impl TextCompleter for ScriptCompleter {
        fn check_cancel(&self) -> Result<(), OptimizeError> {
            (self.hook)()
        }

        fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
            self.called.store(true, Ordering::SeqCst);
            let has_image = call.messages.iter().any(|message| {
                message.content.as_array().is_some_and(|parts| {
                    parts.iter().any(|part| part["type"] == "image_url")
                })
            });
            self.saw_images.store(has_image, Ordering::SeqCst);
            match &self.reply {
                Ok(reply) => Ok(reply.clone()),
                Err(err) => Err(err.clone()),
            }
        }
    }

    fn ok_reply(content: &str, finish: &str) -> Result<TextReply, OptimizeError> {
        Ok(TextReply {
            content: content.into(),
            finish_reason: Some(finish.into()),
            raw_json: None,
        })
    }

    #[test]
    fn run_image_truncated_complete_json_is_usable() {
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"红衣人物站在原背景前"}"#, "length"),
            saw_images: AtomicBool::new(false),
            hook: no_cancel,
        };
        let result = run_image(base_request(), &mut completer).unwrap();
        assert_eq!(result.optimized_prompt, "红衣人物站在原背景前");
        assert!(result.output_incomplete);
        assert_eq!(result.finish_reason.as_deref(), Some("length"));
        assert_eq!(result.input_mode, "text");
        assert!(completer.called.load(Ordering::SeqCst));
    }

    #[test]
    fn run_image_truncated_incomplete_json_keeps_raw() {
        let raw = r#"{"body":"未写完"#;
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(raw, "max_tokens"),
            saw_images: AtomicBool::new(false),
            hook: no_cancel,
        };
        let err = run_image(base_request(), &mut completer).unwrap_err();
        assert_eq!(err.code, error_codes::IMAGE_PROMPT_OUTPUT_INVALID);
        assert_eq!(err.raw_reply.as_deref(), Some(raw));
    }

    fn cancel_now() -> Result<(), OptimizeError> {
        Err(cancelled_error())
    }

    #[test]
    fn run_image_cancel_before_complete_does_not_read_reply() {
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"MUST_NOT_BE_READ"}"#, "stop"),
            saw_images: AtomicBool::new(false),
            hook: cancel_now,
        };
        let err = run_image(base_request(), &mut completer).unwrap_err();
        assert_eq!(err.code, error_codes::OPTIMIZE_CANCELLED);
        assert!(!completer.called.load(Ordering::SeqCst));
    }

    static CANCEL_AFTER_COMPLETE: AtomicU8 = AtomicU8::new(0);
    fn cancel_after_first_ok() -> Result<(), OptimizeError> {
        let n = CANCEL_AFTER_COMPLETE.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            Ok(())
        } else {
            Err(cancelled_error())
        }
    }

    #[test]
    fn run_image_cancel_after_complete_does_not_return_prompt() {
        CANCEL_AFTER_COMPLETE.store(0, Ordering::SeqCst);
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"不该交给调用方"}"#, "stop"),
            saw_images: AtomicBool::new(false),
            hook: cancel_after_first_ok,
        };
        let err = run_image(base_request(), &mut completer).unwrap_err();
        assert_eq!(err.code, error_codes::OPTIMIZE_CANCELLED);
        assert!(completer.called.load(Ordering::SeqCst));
    }

    #[test]
    fn run_image_as_submitted_attaches_original_image() {
        let mut request = base_request();
        request.reference_image_count = 1;
        request.images = vec![SubmittedImage {
            bytes: png_bytes(8, 8),
            declared_order: 1,
        }];
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"看图成稿"}"#, "stop"),
            saw_images: AtomicBool::new(false),
            hook: no_cancel,
        };
        let result = run_image(request, &mut completer).unwrap();
        assert_eq!(result.input_mode, "vision");
        assert_eq!(result.attached_image_count, 1);
        assert!(!result.vision_truncated);
        assert!(completer.saw_images.load(Ordering::SeqCst));
    }

    #[test]
    fn run_image_optional_channel_caps_and_skips_without_vision() {
        let mut request = base_request();
        request.channel = VisionChannel::Optional;
        request.text_vision = TextVisionCaps {
            supports_vision: false,
        };
        request.reference_image_count = MAX_IPC_RELS + 1;
        request.images = (1..=MAX_IPC_RELS + 1)
            .map(|i| SubmittedImage {
                bytes: png_bytes(16, 16),
                declared_order: i,
            })
            .collect();
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"纯文本成稿"}"#, "stop"),
            saw_images: AtomicBool::new(false),
            hook: no_cancel,
        };
        let result = run_image(request, &mut completer).unwrap();
        assert_eq!(result.input_mode, "text");
        assert_eq!(result.attached_image_count, 0);
        assert_eq!(result.vision_skip_reason, VISION_SKIP_NO_VISION);
        assert!(!completer.saw_images.load(Ordering::SeqCst));
    }

    #[test]
    fn run_image_as_submitted_rejects_over_cap_before_complete() {
        let mut request = base_request();
        request.images = (1..=MAX_IPC_RELS + 1)
            .map(|i| SubmittedImage {
                bytes: png_bytes(8, 8),
                declared_order: i,
            })
            .collect();
        let mut completer = ScriptCompleter {
            called: AtomicBool::new(false),
            reply: ok_reply(r#"{"body":"x"}"#, "stop"),
            saw_images: AtomicBool::new(false),
            hook: no_cancel,
        };
        let err = run_image(request, &mut completer).unwrap_err();
        assert!(err.message.contains("上限"));
        assert!(!completer.called.load(Ordering::SeqCst));
    }

    fn install_image_rules(
        mut request: ImageOptimizeRequest,
        files: &BTreeMap<String, String>,
        language: Language,
    ) -> ImageOptimizeRequest {
        request.template = pack_rules(&freeze_from_files(language, &[IMAGE_PROMPT_TASK], files).unwrap()).unwrap();
        request.language = language.key().into();
        request
    }

    #[derive(Default)]
    struct CaptureRounds {
        calls: Vec<TextCall>,
        options: Vec<(Option<u32>, Option<String>)>,
        started: Vec<(u8, u8)>,
        replies: Vec<TextReply>,
    }

    impl TextCompleter for CaptureRounds {
        fn round_started(&mut self, round: u8, limit: u8) -> Result<(), OptimizeError> {
            self.started.push((round, limit));
            Ok(())
        }

        fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
            let reply = self.replies[self.calls.len()].clone();
            self.calls.push(call);
            Ok(reply)
        }

        fn complete_external_round(&mut self, call: TextCall, options: OutputRoundOptions<'_>) -> Result<TextReply, OptimizeError> {
            self.options.push((options.output_token_budget, options.adapter_effort.map(str::to_owned)));
            self.complete(call)
        }
    }

    fn call_text(call: &TextCall) -> String {
        call.messages.iter().map(|message| match &message.content {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n"),
            other => panic!("unexpected message shape: {other}"),
        }).collect::<Vec<_>>().join("\n")
    }

    fn example_reply(files: &BTreeMap<String, String>) -> TextReply {
        let policy: Value = serde_json::from_str(&files[POLICY_FILE]).unwrap();
        ok_reply(&policy["example"].to_string(), "stop").unwrap()
    }

    #[test]
    fn image_configured_round_sends_one_contract_and_accepts_its_example_in_each_language() {
        let files = authored_files();
        let expected = example_reply(&files);
        let example: Value = serde_json::from_str(&expected.content).unwrap();
        for language in [Language::Zh, Language::En] {
            let mut request = install_image_rules(base_request(), &files, language);
            request.reference_image_count = 2;
            let first = SubmittedImage {bytes: png_bytes(8, 8), declared_order: 1};
            let second = SubmittedImage {bytes: png_bytes(6, 12), declared_order: 2};
            request.images = vec![first.clone(), second.clone()];
            let input = request.user_text.clone();
            let mut capture = CaptureRounds { replies: vec![expected.clone()], ..Default::default() };
            let result = run_image(request, &mut capture).unwrap();
            assert_eq!(result.optimized_prompt, example["body"]);
            assert_eq!(result.optimization.stop_reason, crate::optimization::StopReason::ModelStopped);
            assert_eq!(capture.started, [(1, 1)]);
            assert_eq!(capture.options, [(None, Some("medium".into()))]);
            let call = &capture.calls[0];
            assert_eq!(call.messages.len(), 2);
            let contract = crate::template::stable_json(call.schema.as_ref().unwrap()).unwrap();
            let user = call.messages[1].content.as_array().unwrap();
            assert_eq!(user[1]["image_url"]["url"], encode_original_image_bytes(&first.bytes).unwrap().data_url);
            assert_eq!(user[2]["image_url"]["url"], encode_original_image_bytes(&second.bytes).unwrap().data_url);
            let model_text = call_text(call);
            assert_eq!(model_text.matches(&contract).count(), 1);
            assert_eq!(model_text.matches(&input).count(), 1);
            assert_eq!(model_text.matches(&expected.content).count(), 1);
            assert!(model_text.contains("\"previousRound\":null"));
            assert!(!model_text.contains("outputTokenBudget"));
        }
    }

    #[test]
    fn image_configured_rounds_keep_feedback_and_respect_frozen_budget() {
        let mut files = authored_files();
        let fresh_files = {
            let mut new = files.clone();
            let mut policy: Value = serde_json::from_str(&new[POLICY_FILE]).unwrap();
            policy["outputTokenBudget"] = json!(12345);
            policy["adapterEffort"] = json!("low");
            policy["schema"]["properties"]["body"]["description"] = json!("Immutable edited contract");
            new.insert(POLICY_FILE.into(), policy.to_string());
            new
        };
        let body = "---\nname: test\ndescription: Test\nmetadata:\n  bgx-min-model-requests: \"2\"\n  bgx-max-model-requests: \"2\"\n---\nA selected method only once.";
        let mut base = base_request();
        base.method = Some(crate::FrozenSkillBytes {
            stable_id: "test".into(),
            package_digest: bgx_agent_skills_core::digest::package_digest([("SKILL.md", body.as_bytes())]),
            body: body.into(),
            resources: Default::default(),
        });
        let frozen = install_image_rules(base.clone(), &files, Language::En);
        files = fresh_files;
        let fresh = install_image_rules(base, &files, Language::En);
        let round1 = ok_reply(r#"{"body":"Short first draft","passed":false,"continue":false,"feedback":"Keep the sequence"}"#, "stop").unwrap();
        let round2 = example_reply(&files);
        for (request, expected_options, edited) in [
            (frozen, (None, Some("medium".into())), false),
            (fresh, (Some(12345), Some("low".into())), true),
        ] {
            let mut capture = CaptureRounds { replies: vec![round1.clone(), round2.clone()], ..Default::default() };
            let result = run_image(request, &mut capture).unwrap();
            assert!(result.optimization.rounds[0].forced_continue);
            assert_eq!(capture.started, [(1, 2), (2, 2)]);
            assert_eq!(capture.options, [expected_options.clone(), expected_options]);
            let second = call_text(&capture.calls[1]);
            assert_eq!(second.matches("Short first draft").count(), 1);
            assert_eq!(second.matches("Keep the sequence").count(), 1);
            assert_eq!(second.matches("A selected method only once.").count(), 1);
            assert!(second.contains("\"round\":2"));
            assert_eq!(second.contains("Immutable edited contract"), edited);
        }
    }

    #[test]
    fn image_config_rejects_invalid_contract_before_any_round_and_preserves_legacy_snapshot() {
        let original = authored_files();
        for (key, invalid_value) in [
            ("outputTokenBudget", json!(0)),
            ("schema", json!({"type":"string"})),
            ("example", json!({"body":"missing decisions"})),
        ] {
            let mut invalid = original.clone();
            let mut policy: Value = serde_json::from_str(&invalid[POLICY_FILE]).unwrap();
            policy[key] = invalid_value;
            invalid.insert(POLICY_FILE.into(), policy.to_string());
            let request = install_image_rules(base_request(), &invalid, Language::En);
            let mut capture = CaptureRounds::default();
            assert_eq!(run_image(request, &mut capture).unwrap_err().code, error_codes::INTERNAL_PROMPT_CONFIG);
            assert!(capture.calls.is_empty());
            assert!(capture.started.is_empty());
        }
        let mut legacy = original.clone();
        legacy.insert(
            "image-prompt-optimize/request.json".into(),
            include_str!("../../bgx-internal-prompts/resources/internal-prompt-skills/image-prompt-optimize/request.json").into(),
        );
        let mut request = base_request();
        request.language = "en".into();
        request.template = pack_rules(&freeze_from_files(Language::En, &[LEGACY_IMAGE_PROMPT_TASK], &legacy).unwrap()).unwrap();
        let mut capture = CaptureRounds { replies: vec![example_reply(&original)], ..Default::default() };
        let result = run_image(request, &mut capture).unwrap();
        assert_eq!(result.optimization.requests, 1);
        assert!(capture.options.is_empty());
        assert_eq!(capture.calls[0].messages.len(), 3);
    }
}
