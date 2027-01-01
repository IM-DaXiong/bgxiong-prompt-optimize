//! Shared `run_video_optimize` and `compress_video_prompt`.
//! `compress_only` must not enter `run_video_optimize` and must not load a Skill.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::json;

use bgx_video_prompt_contract::author_normalize::{
    normalize_author_reply, partition_author_outcome,
};
use bgx_video_prompt_contract::document::DocumentDraftV1;
use bgx_video_prompt_contract::identity::IdentityLockLine;
use bgx_video_prompt_contract::projection::{
    VideoPromptExpansionPolicy, VideoPromptFrozenMethod, VideoPromptSelectionKind,
    VideoPromptTargetSnapshot,
};
use bgx_video_prompt_contract::inventory::ReferenceMediaInventoryItem;
use bgx_video_prompt_contract::FrozenNegativeContext;

use crate::error::{error_codes, OptimizeError};
use crate::projectors::{compiler_registry, production_registry};
use crate::run::is_provider_output_truncated;
use crate::skill_material::FrozenSkillBytes;
use crate::template::{render_request, unpack_rules};
use crate::text_port::{no_cancel, TextCall, TextCompleter, TextMessage, TextReply};
use crate::video_job::{
    reference_items_for_frozen_target, reference_numbers, run_numbered_video_expression,
    VideoExpressionRejected, VideoExpressionRequest, VideoExpressionResult,
};

#[path = "single_body.rs"]
mod single_body;
pub use single_body::{cite_templates, selected_cite_templates};

#[path = "stage_schema.rs"]
mod stage_schema;

pub use stage_schema::{author_batch_envelope, bind_mother_source_scopes, mother_review_schema};

/// Stage ids stay: video-source-understanding, video-reference-semantics,
/// video-content-optimize, video-content-review, video-expression
/// (plus existing video-expression-review / lyric-source-understanding).
pub const STAGE_REFERENCE: &str = "video-reference-semantics";
pub const STAGE_SOURCE: &str = "video-source-understanding";
pub const STAGE_LYRIC_SOURCE: &str = "lyric-source-understanding";
pub const STAGE_CONTENT: &str = "video-content-optimize";
pub const STAGE_CONTENT_REVIEW: &str = "video-content-review";
pub const STAGE_EXPRESSION: &str = "video-expression";
pub const STAGE_EXPRESSION_REVIEW: &str = "video-expression-review";

/// Official video-motion compress mid paragraph from `model_prompt_prepare`.
const FIXED_PREFIX_ZH: &str = "你是文本压缩编辑。用户的原始内容在紧随其后的 user 消息中给出。\n\
请将内容压缩为不超过 {max_chars} 个 Unicode 标量的单一终稿（计数方式与 Rust 字符串的 chars().count() 一致：每个汉字、拉丁字母、数字、标点各计 1；组合 emoji 可能占多个标量）。";
const FIXED_SUFFIX_ZH: &str = "保持原文语言（中文输入则输出中文，英文输入则输出英文）。不要输出标题、引号、序号、Markdown、代码块或任何解释性前后缀；只输出压缩后的正文一段。";
const VIDEO_MOTION_MID_ZH: &str = "压缩目标用于 AI 视频生成的运动与镜头描述。请保留：主体与动作、镜头运动（推拉摇移等）、节奏与时间顺序、场景/主体连续性、关键道具与冲突点；删除：静态绘画才需要的细节堆砌、与运动无关的长背景散文、重复镜头形容词。若存在明确镜头分段且字数仍超限，优先保留首尾与转折点。";

/// Official mother-author bind inputs from the host's already-frozen ledger.
/// Required when a `video-content-optimize` template is present. The core will
/// not invent shot IDs or a projected ledger, and will not send an unbound schema.
pub struct MotherAuthorBind {
    /// Official taskContext (host `mother_model_view::project_input(ledger)`).
    pub task_context: Value,
    pub expected_shot_ids: Vec<String>,
    pub source_unit_ids: Vec<String>,
    pub quote_candidates: Vec<Value>,
    /// Frozen span source scopes for official `bind_mother_source_scopes`.
    /// Host keeps collection/DB freeze and maps already-frozen `sourceMode` plus
    /// each unit's `unitId`/`writeScope`. `None` skips the bind, matching the
    /// host when no frozen source is present.
    pub source_scope: Option<MotherSourceScopeBind>,
    /// Ledger `sourceMode` for official `normalize_model_draft` provenance.
    /// Host uses `optimize_existing` when the ledger omits it.
    pub source_mode: String,
    /// Ledger `subjectIds` forwarded to official normalize (currently unused by
    /// the official body, kept for signature fidelity).
    pub subject_ids: Vec<String>,
}

/// Frozen input port for official `bind_mother_source_scopes`.
/// Only the fields that binder reads; remaining `frozenSource` fields stay on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MotherSourceScopeBind {
    pub source_mode: MotherSourceMode,
    pub source_units: Vec<MotherSourceUnitScope>,
}

/// Official `sourceMode` closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotherSourceMode {
    Ordinary,
    Span,
}

/// Official `sourceWriteScope` closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotherSourceWriteScope {
    Writable,
    ContextOnly,
    VisualOnly,
    BoundaryOnly,
}

/// Slim official source-unit fields required by `bind_mother_source_scopes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MotherSourceUnitScope {
    pub unit_id: String,
    pub write_scope: MotherSourceWriteScope,
}

/// Host/shell snapshot plus already-collected bytes. No storyId, DbState, or AppHandle.
pub struct VideoOptimizeRequest {
    pub capacity: Option<crate::capacity::CapacityContext>,
    /// Frozen operation limit in Unicode scalars, only when body is the submitted field.
    pub prompt_max_chars: Option<u64>,
    /// For operations that expand/contract markers, only the projected text has this limit.
    pub projected_prompt_max_chars: Option<u64>,
    pub source_text: String,
    pub change_request: Option<String>,
    pub target_snapshot: serde_json::Value,
    pub format_method: FrozenSkillBytes,
    pub content_method: Option<FrozenSkillBytes>,
    pub templates: BTreeMap<String, FrozenSkillBytes>,
    pub expansion_policy: Option<VideoPromptExpansionPolicy>,
    pub negative_context: Option<FrozenNegativeContext>,
    /// Official mother closed-set bind + taskContext. Required for content authoring.
    pub mother_author: Option<MotherAuthorBind>,
    /// Optional official mother-review base (ledger / frozenSource / reviewable IDs).
    /// The authored draft is inserted as `draft` before schema bind. Legacy batches
    /// may omit this; the official binder then uses an empty frozen-source set.
    pub mother_review_base: Option<Value>,
    /// Official frozen format method from `FrozenRunInputs.method.frozen`.
    /// Required; compile must not invent `None`.
    pub method: VideoPromptFrozenMethod,
    /// Official identity lock lines from the host preflight (`identity_locks()`).
    /// Empty is honest only when that official preflight produced no lines.
    pub identity_locks: Vec<IdentityLockLine>,
    /// Same meaning as the host author path: empty source draft allows inferred facts.
    pub allow_inferred: bool,
    /// When the host already has a reviewed mother (project_existing / same-mother
    /// adapt_expand), skip content authoring and compile this document. `None`
    /// is the authoring path.
    pub existing_mother: Option<DocumentDraftV1>,
    /// Structured rows for this request. Expression and review look up
    /// `target_snapshot.referenceUseIds` here. Empty is valid only when that
    /// frozen id list is also empty.
    pub reference_inventory: Vec<ReferenceMediaInventoryItem>,
}

/// Result of the shared four-step optimize. Same shape as expression plus the compiled prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoOptimizePending {
    pub reason: String,
    pub issue_codes: Vec<String>,
}

/// Result of the shared optimize. Same shape as expression plus the compiled
/// prompt, the official mother, and a pending partition when some shots are unreadable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoOptimizeResult {
    pub optimization: crate::OptimizationHistory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bgx_video_prompt_contract::projection::VideoPromptProjectionDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected: Option<VideoExpressionRejected>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_prompt: Option<String>,
    /// Authored or reused mother document the host writes back. Absent when
    /// authoring never produced an owned document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother: Option<DocumentDraftV1>,
    /// Official multi-shot pending (`MODEL_OUTPUT_UNREADABLE` / issue codes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<VideoOptimizePending>,
    /// Official compile source map. Not a wire field; host maps it onto the reviewed candidate.
    #[serde(default, skip)]
    pub source_map: Vec<crate::projectors::port::ProjectionSourceSpan>,
    /// Official compile diagnostics. Not a wire field; host maps them onto the reviewed candidate.
    #[serde(default, skip)]
    pub diagnostics: Vec<crate::projectors::port::ProjectionDiagnostic>,
    /// Official mother-review reply text when the content-review stage ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother_review_raw: Option<String>,
    /// Official expression-review reply text when the expression-review stage ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression_review_raw: Option<String>,
    /// Model review after reference resolution. The host still validates the review
    /// against the reviewed draft and the canonical closed set.
    #[serde(skip)]
    pub expression_review_resolved: Option<Result<String, String>>,
}

impl VideoOptimizeResult {
    pub fn readable_prompt(&self) -> Option<String> {
        self.final_prompt.as_ref().filter(|text| !text.trim().is_empty()).cloned()
    }
}

fn expression_result(mother: DocumentDraftV1, value: VideoExpressionResult, optimization: crate::OptimizationHistory) -> VideoOptimizeResult {
    VideoOptimizeResult {
        optimization,
        draft: value.draft,
        rejected: value.rejected,
        final_prompt: value.final_prompt,
        mother: Some(mother),
        pending: None,
        source_map: value.source_map,
        diagnostics: value.diagnostics,
        mother_review_raw: None,
        expression_review_raw: None,
        expression_review_resolved: None,
    }
}

/// Host-resolved compression request. No FrozenSkillBytes, no provider catalog, no DbState.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoCompressRequest {
    pub source_text: String,
    pub target_max_chars: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoCompressResult {
    pub compressed_text: String,
    pub raw_reply: String,
    #[serde(default)]
    pub output_incomplete: bool,
}

fn text_messages(rows: Vec<(String, String)>) -> Vec<TextMessage> {
    rows.into_iter()
        .map(|(role, content)| TextMessage {
            role,
            content: Value::String(content),
        })
        .collect()
}

fn build_compress_system_prompt(max_chars: usize) -> String {
    format!(
        "{}\n\n{}\n\n{}\n\n{}",
        FIXED_PREFIX_ZH.replace("{max_chars}", &max_chars.to_string()),
        VIDEO_MOTION_MID_ZH,
        include_str!("../../bgx-internal-prompts/resources/internal-prompt-skills/shared/source-fidelity.md"),
        FIXED_SUFFIX_ZH,
    )
}

fn build_second_attempt_system_prompt(max_chars: usize, last_n: usize) -> String {
    let base = build_compress_system_prompt(max_chars);
    format!(
        "{base}\n\n特别注意：上次输出约 {last_n} 个字符，超过上限 {max_chars}。请重新压缩，**输出必须 ≤ {max_chars}**，只输出正文。计数方式同上。"
    )
}

/// Shared compression entry used by the main host and the shell.
/// This is not `run_video_optimize` and must not load a Skill.
pub fn compress_video_prompt<C: TextCompleter>(
    request: VideoCompressRequest,
    completer: &mut C,
) -> Result<VideoCompressResult, OptimizeError> {
    let trimmed = request.source_text.trim();
    if trimmed.is_empty() {
        return Ok(VideoCompressResult {
            compressed_text: String::new(),
            raw_reply: String::new(),
            output_incomplete: false,
        });
    }
    let target = request.target_max_chars as usize;
    if trimmed.chars().count() <= target {
        return Ok(VideoCompressResult {
            compressed_text: trimmed.to_string(),
            raw_reply: String::new(),
            output_incomplete: false,
        });
    }
    let complete = |completer: &mut C, messages: Vec<TextMessage>, attempt: &str| {
        completer.check_cancel()?;
        let reply = completer.complete(TextCall {
            messages,
            json_mode: false,
            schema: None,
            step_label: format!("model_prompt_prepare.compress.{attempt}"),
            check_cancel: no_cancel,
            image_count_policy: crate::text_port::TextImageCountPolicy::ModelCapability,
        })?;
        completer.check_cancel()?;
        Ok::<TextReply, OptimizeError>(reply)
    };
    let first_messages = text_messages(vec![
        ("system".into(), build_compress_system_prompt(target)),
        ("user".into(), trimmed.to_string()),
    ]);
    let first = complete(completer, first_messages, "1")?;
    let s1 = first.content.trim().to_string();
    if s1.is_empty() {
        return Err(OptimizeError::new(
            error_codes::INTERNAL_PROMPT_CONFIG,
            "文本模型返回的压缩结果为空（第一次尝试）",
        ));
    }
    if s1.chars().count() <= target {
        return Ok(VideoCompressResult {
            compressed_text: s1,
            raw_reply: first.content,
            output_incomplete: is_provider_output_truncated(first.finish_reason.as_deref()),
        });
    }
    let user_feedback = format!(
        "你上次输出约 {} 个 Unicode 标量（chars().count()），超过上限 {target}。请重新压缩，输出必须 ≤ {target}，只输出正文。",
        s1.chars().count()
    );
    let second_messages = text_messages(vec![
        (
            "system".into(),
            build_second_attempt_system_prompt(target, s1.chars().count()),
        ),
        ("user".into(), trimmed.to_string()),
        ("assistant".into(), s1),
        ("user".into(), user_feedback),
    ]);
    let second = complete(completer, second_messages, "2")?;
    let s2 = second.content.trim().to_string();
    if s2.is_empty() {
        return Err(OptimizeError::new(
            error_codes::INTERNAL_PROMPT_CONFIG,
            "文本模型返回的压缩结果为空（第二次尝试）",
        ));
    }
    let s2_chars = s2.chars().count();
    Ok(VideoCompressResult {
        compressed_text: s2,
        raw_reply: second.content,
        output_incomplete: is_provider_output_truncated(second.finish_reason.as_deref())
            || s2_chars > target,
    })
}

fn render_stage(
    templates: &BTreeMap<String, FrozenSkillBytes>,
    stage: &str,
    task_context: Value,
    output_contract: &Value,
) -> Result<Vec<TextMessage>, OptimizeError> {
    let material = templates.get(stage).ok_or_else(|| {
        OptimizeError::new(
            error_codes::INTERNAL_PROMPT_CONFIG,
            format!("missing frozen template for stage {stage}"),
        )
    })?;
    let snapshot = unpack_rules(material)?;
    let inputs = BTreeMap::from([
        ("taskContext".into(), task_context),
        ("outputContract".into(), output_contract.clone()),
    ]);
    let rendered = if snapshot.tasks.contains_key(stage) {
        render_request(&snapshot, stage, &inputs)?
    } else {
        let task = snapshot.tasks.keys().next().ok_or_else(|| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                format!("stage {stage} template has no task"),
            )
        })?;
        render_request(&snapshot, task, &inputs)?
    };
    let mut messages = rendered
        .into_iter()
        .map(|message| TextMessage {
            role: message.role,
            content: Value::String(message.content),
        })
        .collect();
    crate::reference_guidance::apply(&mut messages, snapshot.language);
    Ok(messages)
}

fn ensure_registered_projector(target: &VideoPromptTargetSnapshot) -> Result<(), OptimizeError> {
    production_registry()?.require(&target.profile_id, target.profile_version)?;
    if !production_registry()?.supports_input_mode(
        &target.profile_id,
        target.profile_version,
        &target.input_mode,
    ) {
        return Err(OptimizeError::new(
            error_codes::VIDEO_PROMPT_INPUT_MODE_UNSUPPORTED,
            format!(
                "档案 {}@{} 不支持模式 {}",
                target.profile_id, target.profile_version, target.input_mode
            ),
        ));
    }
    let compilers =
        compiler_registry().map_err(|error| OptimizeError::new(error.code(), error.to_string()))?;
    compilers
        .projector(&target.profile_id, target.profile_version)
        .ok_or_else(|| {
            OptimizeError::new(
                error_codes::VIDEO_PROMPT_PROJECTOR_MISSING,
                format!(
                    "没有 {}@{} 的生产投影器，不会改用通用档案。",
                    target.profile_id, target.profile_version
                ),
            )
        })?;
    Ok(())
}

fn expression_language_wire(
    language: &bgx_video_prompt_contract::projection::VideoPromptExpressionLanguage,
) -> &'static str {
    match language {
        bgx_video_prompt_contract::projection::VideoPromptExpressionLanguage::Zh => "zh",
        bgx_video_prompt_contract::projection::VideoPromptExpressionLanguage::En => "en",
    }
}

#[path = "video_round.rs"]
mod video_round;

pub use video_round::{run_video_rewrite, LEGACY_ROUND_TEMPLATE, REWRITE_TEMPLATE, ROUND_TEMPLATE};
use video_round::{RoundCompleter, RoundCompleterContext};

fn format_resource_include(
    request: &VideoOptimizeRequest,
    projector: &dyn crate::projectors::port::VideoPromptProjectionPort,
    target: &VideoPromptTargetSnapshot,
) -> Result<BTreeSet<String>, OptimizeError> {
    let available: Vec<String> = request.format_method.resources.keys().cloned().collect();
    let mode_refs = projector.identity().resource_refs_for_mode(&target.input_mode).to_vec();
    let custom = request.method.selection_kind == VideoPromptSelectionKind::Custom;
    Ok(crate::projectors::select_format_resource_refs(
        &available,
        &target.input_mode,
        custom,
        &mode_refs,
    )
    .into_iter()
    .collect())
}

/// Shared optimize entry. Hosts must not call this for `compress_only`.
pub fn run_video_optimize<C: TextCompleter>(
    request: VideoOptimizeRequest,
    completer: &mut C,
) -> Result<VideoOptimizeResult, OptimizeError> {
    let target: VideoPromptTargetSnapshot = serde_json::from_value(request.target_snapshot.clone())
        .map_err(|error| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                format!("target snapshot is invalid: {error}"),
            )
        })?;
    // Refuse an unregistered or unsupported projector before any model call.
    ensure_registered_projector(&target)?;
    if request.prompt_max_chars.is_some() && request.projected_prompt_max_chars.is_some() {
        return Err(OptimizeError::new(
            error_codes::INTERNAL_PROMPT_CONFIG,
            "Video prompt limits must refer to either the body or the projected text",
        ));
    }

    let mother_context = if request.existing_mother.is_none() {
        let bind = request.mother_author.as_ref().ok_or_else(|| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                "缺少生成提示词母版所需的冻结分镜输入",
            )
        })?;
        let mut schema = stage_schema::mother_run_schema(
            &bind.expected_shot_ids, &bind.source_unit_ids, &bind.quote_candidates,
        )?;
        if let Some(source) = &bind.source_scope {
            stage_schema::bind_mother_source_scopes(&mut schema, source);
        }
        Some((bind, schema))
    } else {
        None
    };
    let references = reference_items_for_frozen_target(&target, &request.reference_inventory)?;
    let numbers = reference_numbers(&references);
    let mut artifact_schema = json!({
        "type": "object",
        "properties": {"expression": crate::video_job::unbound_expression_schema()},
        "additionalProperties": false
    });
    let reference_schema = &mut artifact_schema["properties"]["expression"]["properties"]["lines"]["items"]["properties"]["referenceUseIds"];
    if references.is_empty() {
        reference_schema["maxItems"] = json!(0);
    } else {
        reference_schema["items"]["enum"] = json!(references.iter().filter_map(|item| numbers.number(&item.item_id)).collect::<Vec<_>>());
    }
    let compiler = compiler_registry().map_err(|error| OptimizeError::new(error.code(), error.to_string()))?;
    let projector = compiler.projector(&target.profile_id, target.profile_version)
        .ok_or_else(|| OptimizeError::new(error_codes::VIDEO_PROMPT_PROJECTOR_MISSING, "视频目标缺少投影器"))?;
    let inventory = references.iter().map(crate::video_job::inventory_item).collect::<Result<Vec<_>, _>>()?;
    let voice_ids = projector.speaker_voice_reference_use_ids(&target, &inventory);
    let subject_ids = request.identity_locks.iter().filter(|lock| !lock.token.is_empty())
        .map(|lock| lock.subject_id.clone()).collect();
    let empty_mother = DocumentDraftV1 { shots: Vec::new() };
    let voice_offer = numbers.model_closed_set(
        &bgx_video_prompt_contract::ProjectionClosedSet::new(
            request.existing_mother.as_ref().unwrap_or(&empty_mother), &target,
        ).with_speaker_voice_binding(voice_ids, subject_ids)
    ).speaker_voice_binding_offer();
    if voice_offer.is_null() {
        artifact_schema["properties"]["expression"]["properties"]["speakerVoiceBindings"]["maxItems"] = json!(0);
    }
    if let Some((bind, schema)) = &mother_context {
        artifact_schema["properties"]["mother"] = if bind.expected_shot_ids.len() > 1 {
            stage_schema::author_batch_envelope(schema)
        } else {
            schema.clone()
        };
    }
    if request.capacity.as_ref().is_some_and(crate::capacity::CapacityContext::assess) {
        artifact_schema["properties"]["capacity"] = crate::capacity::schema();
    }
    let single = request.templates.contains_key(ROUND_TEMPLATE);
    if single && (request.templates.contains_key(video_round::V2_ROUND_TEMPLATE) ||
        request.templates.contains_key(LEGACY_ROUND_TEMPLATE)) {
        return Err(OptimizeError::new(error_codes::INTERNAL_PROMPT_CONFIG,"mixed video round generations"));
    }
    if single { single_body::relation_schema(&mut artifact_schema); }
    let response_schema = crate::optimization::response_schema_with_artifacts(Some(&artifact_schema));
    let mut expression_context = json!({
        "sourceText": request.source_text,
        "speakerVoiceBinding": voice_offer,
        "changeRequest": request.change_request,
        "target": { "profileId": target.profile_id, "profileVersion": target.profile_version, "inputMode": target.input_mode, "durationSeconds": target.duration_seconds, "expressionLanguage": expression_language_wire(&target.expression_language) },
        "references": references.iter().map(|item| json!({
            "referenceUseId": numbers.number(&item.item_id),
            "mediaKind": item.media_kind,
            "ordinalWithinKind": item.ordinal_within_kind,
            "label": item.label,
            "audioUsage": item.audio_usage,
        })).collect::<Vec<_>>(),
        "formatMethod": crate::image_job::compose_selected_method_filtered(
            &request.format_method,
            Some(&if single && request.format_method.resources.contains_key("references/video-body.md") {
                BTreeSet::new()
            } else {
                format_resource_include(&request, projector.as_ref(), &target)?
            }),
        )?,
        "contentMethod": request.content_method.as_ref().map(|skill| &skill.body),
        "existingMother": request.existing_mother,
        "identityLocks": request.identity_locks.iter().map(|lock| json!({"shotId":lock.shot_id, "subjectId":lock.subject_id, "text":lock.text, "token":lock.token})).collect::<Vec<_>>(),
        "expansionPolicy": request.expansion_policy,
        "negativeContext": request.negative_context,
    });
    if let Some(max_chars) = request.projected_prompt_max_chars {
        expression_context["projectedPromptMaxChars"] = json!(max_chars);
    }
    let mut content_view = mother_context.as_ref().map(|(bind, _)|
        bgx_video_prompt_contract::project_mother_input(&bind.task_context));
    let official_content = single && single_body::prepare(
        &request, &target, &references, &mut expression_context, &mut content_view,
    )?;
    let configured = [ROUND_TEMPLATE, video_round::V2_ROUND_TEMPLATE, LEGACY_ROUND_TEMPLATE].into_iter()
        .find_map(|task| request.templates.get(task).map(|material| (task, material)))
        .map(|(task, material)| {
        RoundCompleter::new(
            completer,
            task,
            material,
            RoundCompleterContext {
                content: content_view,
                official_content,
                expression: expression_context.clone(),
                capacity: request.capacity.as_ref(),
                prompt_max_chars: request.prompt_max_chars,
            },
        )
    }).transpose()?;
    let messages = if configured.is_some() {
        Vec::new()
    } else {
        if request.prompt_max_chars.is_some() {
            return Err(OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                "A bounded video prompt requires a frozen output contract template",
            ));
        }
        let mut messages = Vec::new();
        if let Some((bind, _)) = &mother_context {
            messages.extend(render_stage(
                &request.templates, STAGE_CONTENT,
                bgx_video_prompt_contract::project_mother_input(&bind.task_context),
                &response_schema,
            )?);
        }
        messages.extend(render_stage(
            &request.templates, STAGE_EXPRESSION, expression_context,
            &response_schema,
        )?);
        messages.push(TextMessage {
            role: "system".into(),
            content: json!("在同一轮提供目标格式的完整正文 body 和结构化 artifacts。有已有母版时以它为底稿，否则同时生成 artifacts.mother。按 expansionPolicy 处理扩写；允许扩写时，新增事实写在 artifacts.expression.proposedFacts，正文引用该事实。表达对象写入 artifacts.expression，引用同一母版的事实与引文 ID，素材引用用输入给出的编号。有内容方法时按内容方法本轮清单自评内容，按格式 Skill 自评格式。"),
        });
        messages
    };
    let call = TextCall {
            messages,
            json_mode: true,
            schema: Some(artifact_schema),
            step_label: "video-optimize".into(),
            check_cancel: no_cancel,
            image_count_policy: crate::text_port::TextImageCountPolicy::ModelCapability,
    };
    let skills = request.content_method.iter().chain(std::iter::once(&request.format_method));
    let round = match configured {
        Some(mut model) => crate::capacity::execute(call, skills, &mut model, request.capacity.as_ref())?,
        None => crate::capacity::execute(call, skills, completer, request.capacity.as_ref())?,
    };
    if round.optimization.stop_reason == crate::StopReason::Paused {
        let mut result = body_only_video_result(round.body, round.optimization);
        result.final_prompt = None;
        return Ok(result);
    }
    let raw: Value = serde_json::from_str(&round.reply.content)
        .map_err(|error| OptimizeError::new(error_codes::IMAGE_PROMPT_OUTPUT_INVALID, error.to_string()))?;
    // A usable body survives malformed auxiliaries. Do not certify a projection
    // if the model misplaced fields outside the declared artifact objects.
    if single {
        let allowed = &response_schema["properties"]["artifacts"]["properties"];
        if raw["artifacts"].as_object().is_some_and(|rows| rows.keys().any(|key| allowed.get(key).is_none())) {
            return Ok(body_only_video_result(round.body, round.optimization));
        }
    }
    let mother = if let Some(existing) = request.existing_mother.clone() {
        existing
    } else if let Some((mother_author, mother_schema)) = &mother_context {
        let author_reply = raw["artifacts"]["mother"].to_string();
        let shot_item_schema = mother_schema.get("properties").and_then(|value| value.get("shots")).and_then(|value| value.get("items"));
        let (draft, issues) = normalize_author_reply(
            &author_reply,
            &mother_author.expected_shot_ids,
            if mother_author.source_mode.is_empty() {
                "optimize_existing"
            } else {
                &mother_author.source_mode
            },
            request.allow_inferred,
            &mother_author.subject_ids,
            &mother_author.source_unit_ids,
            shot_item_schema,
        );
        let Ok(parts) = partition_author_outcome(&mother_author.expected_shot_ids, &draft, &issues) else {
            return Ok(body_only_video_result(round.body, round.optimization));
        };
        if parts.iter().any(|part| part.pending_reason.is_some()) {
            return Ok(body_only_video_result(round.body, round.optimization));
        }
        DocumentDraftV1 {
            shots: parts.into_iter().filter_map(|part| part.draft).collect(),
        }
    } else {
        return Ok(body_only_video_result(round.body, round.optimization));
    };
    if single {
        let closed = bgx_video_prompt_contract::ProjectionClosedSet::new(&mother, &target)
            .with_expansion_policy(request.expansion_policy.clone())
            .with_negative_context(request.negative_context.clone())
            .with_speaker_voice_binding(projector.speaker_voice_reference_use_ids(&target, &inventory),
                request.identity_locks.iter().filter(|lock| !lock.token.is_empty()).map(|lock| lock.subject_id.clone()).collect());
        let mut result = body_only_video_result(round.body, round.optimization);
        if let Some(draft) = single_body::relations(raw["artifacts"]["expression"].clone(),
            result.final_prompt.as_deref().unwrap_or_default(), &numbers, &closed) {
            if let Ok(document) = bgx_video_prompt_contract::expanded_document(&mother, &draft, request.expansion_policy.as_ref()) {
                result.mother = Some(document);
                result.draft = Some(draft);
            }
        }
        return Ok(result);
    }
    let expression_template = request
        .templates
        .get(STAGE_EXPRESSION)
        .cloned()
        .ok_or_else(|| {
            OptimizeError::new(
                error_codes::INTERNAL_PROMPT_CONFIG,
                "run_video_optimize requires a video-expression template",
            )
        })?;
    let expression_request = VideoExpressionRequest {
        profile_id: target.profile_id.clone(),
        profile_version: target.profile_version,
        input_mode: target.input_mode.clone(),
        format_method: request.format_method.clone(),
        content_method: request.content_method.clone(),
        mother: mother.clone(),
        references,
        capability_snapshot: request.target_snapshot.clone(),
        duration_seconds: target.duration_seconds,
        expression_language: expression_language_wire(&target.expression_language).to_owned(),
        template: expression_template,
        images: Vec::new(),
        expansion_policy: request.expansion_policy.clone(),
        negative_context: request.negative_context.clone(),
        method: Some(request.method.clone()),
        identity_locks: request.identity_locks.clone(),
    };
    let result = run_numbered_video_expression(
        &expression_request,
        &numbers,
        Some((&request.source_text, request.change_request.as_deref())),
        |_| Ok(TextReply { content: raw["artifacts"]["expression"].to_string(),
            finish_reason: round.reply.finish_reason.clone(), raw_json: None }),
    );
    match result {
        Ok(mut result) if result.final_prompt.is_some() => {
            // With no projector-owned output, the selected method's complete body is the
            // deliverable. The structured lines still describe the mother and its references.
            if target.profile_id == "generic"
                && request.method.selection_kind == bgx_video_prompt_contract::projection::VideoPromptSelectionKind::Custom
                && result.source_map.iter().all(|span| matches!(span.origin, crate::projectors::port::ProjectionSpanOrigin::ExpressionLine { .. }))
                && result.final_prompt.as_deref() != Some(round.body.as_str())
            {
                result.final_prompt = Some(round.body);
                result.source_map.clear(); // Offsets in the joined lines do not address the body.
            }
            let mother = match &result.draft {
                Some(draft) => bgx_video_prompt_contract::expanded_document(&mother, draft, request.expansion_policy.as_ref())
                    .map_err(|code| OptimizeError::new(code.clone(), code))?,
                None => mother,
            };
            Ok(expression_result(mother, result, round.optimization))
        }
        _ => Ok(body_only_video_result(round.body, round.optimization)),
    }
}

fn body_only_video_result(body: String, optimization: crate::OptimizationHistory) -> VideoOptimizeResult {
    VideoOptimizeResult {
        optimization,
        draft: None,
        rejected: None,
        final_prompt: Some(body),
        mother: None,
        pending: None,
        source_map: Vec::new(),
        diagnostics: Vec::new(),
        mother_review_raw: None,
        expression_review_raw: None,
        expression_review_resolved: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::OptimizeError;
    use crate::text_port::{TextCall, TextCompleter, TextReply};
    use std::sync::Mutex;

    struct RecordingCompleter {
        labels: Mutex<Vec<String>>,
        replies: Mutex<Vec<TextReply>>,
    }

    impl TextCompleter for RecordingCompleter {
        fn complete(&mut self, call: TextCall) -> Result<TextReply, OptimizeError> {
            self.labels.lock().unwrap().push(call.step_label.clone());
            let mut replies = self.replies.lock().unwrap();
            if replies.is_empty() {
                return Err(OptimizeError::new("TEST", "no scripted reply"));
            }
            Ok(replies.remove(0))
        }
    }

    #[test]
    fn compress_video_prompt_skips_the_model_when_already_under_target() {
        let mut completer = RecordingCompleter {
            labels: Mutex::new(Vec::new()),
            replies: Mutex::new(Vec::new()),
        };
        let result = compress_video_prompt(
            VideoCompressRequest {
                source_text: "短稿".into(),
                target_max_chars: 10,
            },
            &mut completer,
        )
        .unwrap();
        assert_eq!(result.compressed_text, "短稿");
        assert!(completer.labels.lock().unwrap().is_empty());
    }

    #[test]
    fn compress_video_prompt_does_not_load_a_skill_or_enter_optimize() {
        let mut completer = RecordingCompleter {
            labels: Mutex::new(Vec::new()),
            replies: Mutex::new(vec![TextReply {
                content: "压缩后的运动描述".into(),
                finish_reason: Some("stop".into()),
                raw_json: None,
            }]),
        };
        let long = "镜头向前推进，".repeat(20);
        let result = compress_video_prompt(
            VideoCompressRequest {
                source_text: long,
                target_max_chars: 8,
            },
            &mut completer,
        )
        .unwrap();
        assert_eq!(result.compressed_text, "压缩后的运动描述");
        assert_eq!(
            completer.labels.lock().unwrap().as_slice(),
            ["model_prompt_prepare.compress.1"]
        );
    }
}
