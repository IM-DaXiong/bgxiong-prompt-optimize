//! T30: public `run_video_optimize` stage labels and expression-schema handoff.
//! Compress-only coverage stays in the existing lib tests and is cited, not copied.

mod common;

use std::collections::BTreeMap;

use bgx_prompt_optimize::error::error_codes;
use bgx_prompt_optimize::projectors::compiler_registry;
use bgx_prompt_optimize::projectors::port::{ProjectionCompileInput, ReviewedMother};
use bgx_prompt_optimize::video_run::{
    run_video_optimize, MotherAuthorBind, VideoOptimizeRequest, STAGE_CONTENT, STAGE_EXPRESSION,
};
use bgx_prompt_optimize::{FrozenSkillBytes, OptimizeError, TextReply};
use common::{
    content_template, expression_request, expression_template,
    format_method, frozen_method, mother, ok_reply, target_value, RecordingCompleter, MOTHER_AUTHOR_REPLY,
    VALID_EXPRESSION_REPLY,
};

#[test]
fn run_video_optimize_authors_and_compiles_in_one_request() {
    let mut templates: BTreeMap<String, FrozenSkillBytes> = BTreeMap::new();
    templates.insert(STAGE_CONTENT.to_owned(), content_template());
    templates.insert(STAGE_EXPRESSION.to_owned(), expression_template());

    let request = VideoOptimizeRequest {
        capacity: None,
        prompt_max_chars: None,
        projected_prompt_max_chars: None,
        source_text: "She walks.".into(),
        change_request: None,
        target_snapshot: target_value("generic", 1, "text_to_video"),
        format_method: format_method(),
        content_method: None,
        templates,
        expansion_policy: None,
        negative_context: None,
        mother_author: Some(MotherAuthorBind {
            task_context: serde_json::json!({"sourceText": "She walks."}),
            expected_shot_ids: vec!["s1".into()],
            source_unit_ids: vec!["u1".into()],
            quote_candidates: vec![],
            source_scope: None,
            source_mode: "optimize_existing".into(),
            subject_ids: vec![],
        }),
        mother_review_base: None,
        method: frozen_method("generic", 1),
        identity_locks: Vec::new(),
        allow_inferred: false,
        existing_mother: None,
        reference_inventory: Vec::new(),
    };
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY),
    ]);
    let result = run_video_optimize(request, &mut completer).expect("scripted mother and draft");

    assert_eq!(
        completer
            .calls
            .iter()
            .map(|call| call.step_label.as_str())
            .collect::<Vec<_>>(),
        vec!["video-optimize"]
    );
    let content_schema = completer.calls[0]
        .schema
        .as_ref()
        .expect("round must send the official mother schema");
    assert_eq!(
        content_schema["properties"]["artifacts"]["properties"]["mother"]["properties"]["shots"]["items"]["properties"]["shotId"]["enum"],
        serde_json::json!(["s1"])
    );
    let authored = mother();
    let expr_request = expression_request("generic", 1, "text_to_video");
    let target = bgx_prompt_optimize::video_job::target_from_request(&expr_request).unwrap();
    let draft = result
        .draft
        .expect("optimize success must retain the draft");
    let prompt = result.final_prompt.expect("optimize success must compile");
    assert!(result.rejected.is_none());
    let compiled = compiler_registry()
        .unwrap()
        .projector("generic", 1)
        .unwrap()
        .compile(&ProjectionCompileInput {
            mother: ReviewedMother {
                document: &authored,
                canonical_fingerprint: "unused-for-generic-text",
            },
            references: &[],
            identity_locks: &[],
            target: &target,
            method: Some(&frozen_method("generic", 1)),
            expression: Some(&draft),
        })
        .unwrap();
    assert_eq!(prompt, compiled.text);
    assert_eq!(result.source_map, compiled.source_map);
    assert_eq!(result.diagnostics, compiled.diagnostics);
    assert!(result.mother_review_raw.is_none());
    assert!(result.expression_review_raw.is_none());
}

#[test]
fn run_video_optimize_refuses_unregistered_projector_before_any_complete() {
    let mut templates = BTreeMap::new();
    templates.insert(STAGE_CONTENT.to_owned(), content_template());
    templates.insert(STAGE_EXPRESSION.to_owned(), expression_template());
    let request = VideoOptimizeRequest {
        capacity: None,
        prompt_max_chars: None,
        projected_prompt_max_chars: None,
        source_text: "She walks.".into(),
        change_request: None,
        target_snapshot: target_value("HappyHorse", 1, "text_to_video"),
        format_method: format_method(),
        content_method: None,
        templates,
        expansion_policy: None,
        negative_context: None,
        mother_author: Some(MotherAuthorBind {
            task_context: serde_json::json!({"sourceText": "She walks."}),
            expected_shot_ids: vec!["s1".into()],
            source_unit_ids: vec!["u1".into()],
            quote_candidates: vec![],
            source_scope: None,
            source_mode: "optimize_existing".into(),
            subject_ids: vec![],
        }),
        mother_review_base: None,
        method: frozen_method("generic", 1),
        identity_locks: Vec::new(),
        allow_inferred: false,
        existing_mother: None,
        reference_inventory: Vec::new(),
    };
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY),
    ]);
    let err = run_video_optimize(request, &mut completer).expect_err("unregistered");
    assert_eq!(err.code, error_codes::VIDEO_PROMPT_PROJECTOR_MISSING);
    assert!(completer.calls.is_empty());
}

fn stage_templates() -> BTreeMap<String, FrozenSkillBytes> {
    let mut templates = BTreeMap::new();
    templates.insert(STAGE_CONTENT.to_owned(), content_template());
    templates.insert(STAGE_EXPRESSION.to_owned(), expression_template());
    templates.insert(
        bgx_prompt_optimize::video_run::STAGE_CONTENT_REVIEW.to_owned(),
        content_template(),
    );
    templates.insert(
        bgx_prompt_optimize::video_run::STAGE_EXPRESSION_REVIEW.to_owned(),
        common::expression_review_template(),
    );
    templates
}

fn image_row(id: &str, ordinal: u32) -> bgx_video_prompt_contract::inventory::ReferenceMediaInventoryItem {
    bgx_video_prompt_contract::inventory::ReferenceMediaInventoryItem {
        token: format!("tok-{id}"),
        media_kind: "reference_image".into(),
        label: format!("label-{id}"),
        item_id: id.into(),
        ordinal_within_kind: ordinal,
        ..Default::default()
    }
}

fn target_with(profile_id: &str, profile_version: u64, input_mode: &str, ids: &[&str]) -> serde_json::Value {
    let mut value = target_value(profile_id, profile_version, input_mode);
    value["referenceUseIds"] = serde_json::json!(ids);
    value
}

fn citing_reply(ids: &[&str]) -> String {
    serde_json::json!({
        "lines": [{
            "shotId": "s1",
            "factIds": ["f1"],
            "quoteIds": [],
            "referenceUseIds": ids,
            "text": "She walks."
        }],
        "conflicts": []
    })
    .to_string()
}

fn optimize_case(
    profile_id: &str,
    profile_version: u64,
    input_mode: &str,
    ids: &[&str],
    inventory: Vec<bgx_video_prompt_contract::inventory::ReferenceMediaInventoryItem>,
) -> VideoOptimizeRequest {
    VideoOptimizeRequest {
        capacity: None,
        prompt_max_chars: None,
        projected_prompt_max_chars: None,
        source_text: "She walks.".into(),
        change_request: None,
        target_snapshot: target_with(profile_id, profile_version, input_mode, ids),
        format_method: format_method(),
        content_method: None,
        templates: stage_templates(),
        expansion_policy: None,
        negative_context: None,
        mother_author: Some(MotherAuthorBind {
            task_context: serde_json::json!({"sourceText": "She walks."}),
            expected_shot_ids: vec!["s1".into()],
            source_unit_ids: vec!["u1".into()],
            quote_candidates: vec![],
            source_scope: None,
            source_mode: "optimize_existing".into(),
            subject_ids: vec![],
        }),
        mother_review_base: None,
        method: frozen_method(profile_id, profile_version),
        identity_locks: Vec::new(),
        allow_inferred: false,
        existing_mother: None,
        reference_inventory: inventory,
    }
}

fn schema_reference_ids(schema: &serde_json::Value) -> Vec<String> {
    schema["properties"]["artifacts"]["properties"]["expression"]["properties"]["lines"]["items"]["properties"]["referenceUseIds"]["items"]["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

fn payload_references(call: &common::CapturedCall) -> Vec<serde_json::Value> {
    for text in &call.contents {
        let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
        let Some(Ok(value)) = values.next() else {
            continue;
        };
        if let Some(rows) = value.get("references").and_then(|item| item.as_array()) {
            return rows.clone();
        }
    }
    panic!("expression payload did not include references: {:?}", call.contents);
}

fn reference_identity(rows: &[serde_json::Value]) -> Vec<(String, u64)> {
    rows.iter()
        .map(|row| {
            (
                row["referenceUseId"].as_str().unwrap().to_string(),
                row["ordinalWithinKind"].as_u64().unwrap(),
            )
        })
        .collect()
}


#[test]
fn expression_preserves_frozen_reference_rows_without_automatic_review() {
    use bgx_prompt_optimize::projectors::port::ProjectionSpanOrigin;

    let inventory = vec![
        image_row("img-c", 3),
        image_row("img-a", 1),
        image_row("img-b", 2),
    ];
    let frozen_order = ["img-c", "img-a", "img-b"];
    let model_order = ["image3", "image1", "image2"];
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&model_order)),
    ]);
    let result = run_video_optimize(
        optimize_case(
            "seedance",
            1,
            "multi_image_to_video",
            &frozen_order,
            inventory.clone(),
        ),
        &mut completer,
    )
    .expect("seedance three-image optimize");
    assert_eq!(
        completer.calls.iter().map(|call| call.step_label.as_str()).collect::<Vec<_>>(),
        vec!["video-optimize"]
    );
    let expression = &completer.calls[0];
    let schema_ids = schema_reference_ids(expression.schema.as_ref().unwrap());
    assert_eq!(schema_ids.len(), 3);
    for id in &model_order {
        assert!(schema_ids.iter().any(|item| item == id), "{id} missing from schema");
    }
    assert_ne!(
        expression.schema.as_ref().unwrap()["properties"]["artifacts"]["properties"]["expression"]["properties"]["lines"]["items"]["properties"]["referenceUseIds"]["maxItems"],
        serde_json::json!(0)
    );
    let expression_rows = payload_references(expression);
    let expected = vec![
        ("image3".into(), 3u64),
        ("image1".into(), 1),
        ("image2".into(), 2),
    ];
    assert_eq!(reference_identity(&expression_rows), expected);
    assert!(result.rejected.is_none());
    let prompt = result.final_prompt.expect("compiled");
    let projector = compiler_registry().unwrap().projector("seedance", 1).unwrap();
    for ordinal in [1u32, 2, 3] {
        let token = projector.reference_token("reference_image", ordinal).expect("seedance image token");
        assert!(prompt.contains(&token), "{token} missing from {prompt}");
    }
    let mapped: Vec<String> = result
        .source_map
        .iter()
        .filter_map(|span| match &span.origin {
            ProjectionSpanOrigin::ReferenceUse { reference_use_id } => Some(reference_use_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(mapped, frozen_order);
    assert!(result.mother_review_raw.is_none());
    assert!(result.expression_review_raw.is_none());
    assert!(result.expression_review_resolved.is_none());

    let mut generic = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&["image1"])),
    ]);
    let generic_result = run_video_optimize(
        optimize_case("generic", 1, "multi_image_to_video", &["img-a"], vec![image_row("img-a", 1)]),
        &mut generic,
    )
    .expect("generic single image");
    assert_eq!(generic.calls.len(), 1);
    assert!(schema_reference_ids(generic.calls[0].schema.as_ref().unwrap()).contains(&"image1".to_string()));
    assert!(generic_result.final_prompt.is_some());
    assert!(generic_result.expression_review_raw.is_none());

    let mut h3 = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&["image1"])),
    ]);
    let h3_result = run_video_optimize(
        optimize_case("h3", 1, "multi_image_to_video", &["img-a"], vec![image_row("img-a", 1)]),
        &mut h3,
    )
    .expect("h3 single image");
    let h3_projector = compiler_registry().unwrap().projector("h3", 1).unwrap();
    let h3_token = h3_projector.reference_token("reference_image", 1).unwrap();
    assert!(h3_result.final_prompt.unwrap().contains(&h3_token));
    assert_eq!(h3.calls.len(), 1);
}

#[test]
fn empty_line_references_still_keep_the_frozen_rows_in_expression() {
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY),
    ]);
    let result = run_video_optimize(
        optimize_case("generic", 1, "multi_image_to_video", &["img-a"], vec![image_row("img-a", 1)]),
        &mut completer,
    )
    .expect("omitted line reference is legal");
    assert_eq!(completer.calls.last().unwrap().step_label, "video-optimize");
    assert_eq!(reference_identity(&payload_references(&completer.calls[0])), vec![("image1".into(), 1)]);
    assert!(result.final_prompt.is_some());
    assert!(result.expression_review_raw.is_none());

    let mut plain = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY),
    ]);
    run_video_optimize(
        optimize_case("generic", 1, "text_to_video", &[], Vec::new()),
        &mut plain,
    )
    .expect("text mode without references");
    assert!(payload_references(&plain.calls[0]).is_empty());
    assert_eq!(
        plain.calls[0].schema.as_ref().unwrap()["properties"]["artifacts"]["properties"]["expression"]["properties"]["lines"]["items"]["properties"]["referenceUseIds"]["maxItems"],
        serde_json::json!(0)
    );
}

#[test]
fn unknown_reference_and_missing_row_stop_before_format_review() {
    use bgx_prompt_optimize::video_run::STAGE_EXPRESSION_REVIEW;
    let mut unknown = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&["not-frozen"])),
    ]);
    let result = run_video_optimize(
        optimize_case("generic", 1, "multi_image_to_video", &["img-a"], vec![image_row("img-a", 1)]),
        &mut unknown,
    )
    .expect("unknown id is a rejected draft, not a transport error");
    assert!(result.draft.is_none());
    assert!(result.final_prompt.is_some());
    assert!(result.expression_review_raw.is_none());
    assert!(unknown.calls.iter().all(|call| call.step_label != STAGE_EXPRESSION_REVIEW));
    assert_eq!(unknown.calls.len(), 1);

    let mut missing = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&["image1"])),
    ]);
    let err = run_video_optimize(
        optimize_case("generic", 1, "multi_image_to_video", &["img-a"], Vec::new()),
        &mut missing,
    )
    .expect_err("missing inventory row");
    assert_eq!(err.code, error_codes::VIDEO_PROMPT_REFERENCE_ROW_MISSING);
    assert!(missing.calls.is_empty());
    assert!(missing.calls.iter().all(|call| call.step_label != STAGE_EXPRESSION && call.step_label != STAGE_EXPRESSION_REVIEW));

    let conflict = image_row("img-a", 1);
    let other = image_row("img-a", 2);
    let err = run_video_optimize(
        optimize_case("generic", 1, "multi_image_to_video", &["img-a"], vec![conflict, other]),
        &mut RecordingCompleter::new(vec![ok_reply(MOTHER_AUTHOR_REPLY, "stop")]),
    )
    .expect_err("conflicting rows");
    assert_eq!(err.code, error_codes::VIDEO_PROMPT_REFERENCE_ROW_CONFLICT);
}

#[test]
fn manual_format_preserves_the_finished_body_when_expression_lines_only_summarize_it() {
    let request = optimize_case("generic", 1, "multi_image_to_video", &[], vec![]);
    let mut reply = round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&reply.content).unwrap();
    let body = "detailed_description:\n[Shot 1] She walks.\n[Shot 2] At 00:05.400, the camera cuts to the door.";
    value["body"] = body.into();
    reply.content = value.to_string();
    let mut model = RecordingCompleter::new(vec![Ok(reply)]);
    let result = run_video_optimize(request, &mut model).unwrap();
    assert_eq!(result.final_prompt.as_deref(), Some(body));
    assert!(result.draft.is_some());
    assert!(result.source_map.is_empty());
}

#[test]
fn ordinary_speech_flows_inline_to_a_single_h3_document() {
    let source = "Worker: 把箱子放这里。 Her colleague moves the box. Worker: 谢谢。";
    let request = || {
        let mut request = optimize_case("generic", 1, "text_to_video", &[], vec![]);
        request.templates.retain(|stage, _| stage == STAGE_CONTENT || stage == STAGE_EXPRESSION);
        request.templates.insert(bgx_prompt_optimize::video_run::STAGE_SOURCE.into(), content_template());
        request.templates.insert(bgx_prompt_optimize::video_run::STAGE_LYRIC_SOURCE.into(), content_template());
        request.source_text = source.into();
        request.mother_author.as_mut().unwrap().task_context = serde_json::json!({"currentDraft": source});
        request
    };
    let mut mother: serde_json::Value = serde_json::from_str(MOTHER_AUTHOR_REPLY).unwrap();
    mother["shots"][0]["facts"][0]["text"] = serde_json::json!(source);
    let mut expression: serde_json::Value = serde_json::from_str(VALID_EXPRESSION_REPLY).unwrap();
    let final_body = "integrated_multimodal_description: The worker (S1) says <d>[Chinese] 把箱子放这里。</d> before the box moves. Then she says <d>[Chinese] 谢谢。</d>\noverall_soundscape: Unspecified.\nnon_diegetic_music: Unspecified.";
    expression["lines"][0]["text"] = serde_json::json!(final_body);
    let mut completer = RecordingCompleter::new(vec![
        round_reply(&mother.to_string(), &expression.to_string()),
    ]);

    let result = run_video_optimize(request(), &mut completer).unwrap();
    let content_schema = &completer.calls[0].schema.as_ref().unwrap()["properties"]["artifacts"]["properties"]["mother"];
    assert_eq!(content_schema["properties"]["shots"]["items"]["properties"]["quotes"]["maxItems"], 0);
    assert!(result.mother.unwrap().shots[0].quotes.is_empty());
    assert!(completer.calls[0].contents.join("\n").contains(source));
    assert_eq!(result.final_prompt.as_deref(), Some(final_body));
    assert_eq!(completer.calls.len(), 1);

    mother["shots"][0]["facts"][0]["quotes"] = serde_json::json!(["Q1"]);
    let mut completer = RecordingCompleter::new(vec![round_reply(&mother.to_string(), VALID_EXPRESSION_REPLY)]);
    let result = run_video_optimize(request(), &mut completer).unwrap();
    assert!(result.mother.is_none());
    assert!(result.final_prompt.is_some());
    assert_eq!(completer.calls.len(), 1);
}

#[test]
fn native_video_projectors_preserve_inline_speech() {
    let speech = "请把箱子放这里。";
    for (profile, version, mode) in [
        ("h3", 1, "text_to_video"),
        ("wan", 1, "text_to_video"),
        ("seedance", 1, "text_to_video"),
    ] {
        let mut request = optimize_case(profile, version, mode, &[], vec![]);
        request.templates.retain(|stage, _| stage == STAGE_CONTENT || stage == STAGE_EXPRESSION);
        let source = format!("The worker looks up and says: {speech}");
        request.mother_author.as_mut().unwrap().task_context = serde_json::json!({"currentDraft": source});
        let mut mother: serde_json::Value = serde_json::from_str(MOTHER_AUTHOR_REPLY).unwrap();
        mother["shots"][0]["facts"][0]["text"] = serde_json::json!(source);
        let mut expression: serde_json::Value = serde_json::from_str(VALID_EXPRESSION_REPLY).unwrap();
        expression["lines"][0]["text"] = serde_json::json!(source);
        let mut completer = RecordingCompleter::new(vec![
            round_reply(&mother.to_string(), &expression.to_string()),
        ]);
        let result = run_video_optimize(request, &mut completer)
            .unwrap_or_else(|error| panic!("{profile}: {error:?}"));
        let text = result.final_prompt.unwrap_or_else(|| panic!("{profile} did not compile"));
        assert_eq!(text.matches(speech).count(), 1, "{profile}: {text}");
        assert!(result.mother.unwrap().shots[0].quotes.is_empty(), "{profile}");
    }
}


#[test]
fn all_registered_profiles_use_the_same_reference_number_contract() {
    let registry = bgx_prompt_optimize::production_registry().unwrap();
    for profile in registry.identities() {
        let mode = profile.input_modes.iter()
            .find(|mode| mode.required_media == ["reference_image"])
            .or_else(|| profile.input_modes.iter().find(|mode| mode.required_media == ["first_frame"]))
            .unwrap_or_else(|| panic!("{} needs a reference fixture", profile.key()));
        let kind = mode.required_media[0];
        let number = if kind == "first_frame" { "firstFrame1" } else { "image1" };
        let id = "74b95d32-74e7-4959-94f2-34bf8aa3a831";
        let mut row = image_row(id, 1);
        row.label = "reference".into();
        row.binding_id = Some(id.into());
        row.media_kind = kind.into();
        let mut completer = RecordingCompleter::new(vec![
            round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&[number])),
        ]);
        let result = run_video_optimize(
            optimize_case(profile.profile_id, profile.profile_version, mode.id, &[id], vec![row]),
            &mut completer,
        ).unwrap_or_else(|error| panic!("{}: {error:?}", profile.key()));
        assert!(result.final_prompt.is_some(), "{}: {:?}", profile.key(), result.rejected);
        assert_eq!(result.draft.unwrap().lines[0].reference_use_ids, [id]);
        assert_eq!(schema_reference_ids(completer.calls[0].schema.as_ref().unwrap()), [number]);
        for call in &completer.calls[..] {
            assert!(call.contents.join("\n").contains(number), "{}", profile.key());
            assert!(!call.contents.join("\n").contains(id), "{}", profile.key());
        }
    }
}

#[test]
fn seven_picture_h3_replay_rejects_unknown_numbers_and_old_ids() {
    let ids = [
        "74b95d32-74e7-4959-94f2-34bf8aa3a831", "picture-use-2", "picture-use-3",
        "picture-use-4", "picture-use-5", "picture-use-6", "picture-use-7",
    ];
    let numbers = ["image1", "image2", "image3", "image4", "image5", "image6", "image7"];
    for language in ["zh", "en"] {
        for first in ["image1", "image8", "74b95d32-74f7-4959-94f2-34bf8aa3a831",
            "74b95d32-74b7-4959-94f2-34bf8aa3a831", ids[0]] {
            let mut reply_numbers = numbers;
            reply_numbers[0] = first;
            let expression_reply = citing_reply(&reply_numbers);
            let mut completer = RecordingCompleter::new(vec![
                round_reply(MOTHER_AUTHOR_REPLY, &expression_reply),
            ]);
            let rows = ids.iter().enumerate().map(|(i, id)| {
                let mut row = image_row(id, i as u32 + 1);
                row.label = "picture".into();
                row
            }).collect();
            let mut request = optimize_case("generic", 1, "multi_image_to_video", &ids, rows);
            request.format_method.stable_id = "h3-prompt-writing".into();
            request.target_snapshot["expressionLanguage"] = serde_json::json!(language);
            let result = run_video_optimize(request, &mut completer).unwrap();
            assert_eq!(schema_reference_ids(completer.calls[0].schema.as_ref().unwrap()), numbers);
            assert!(!completer.calls[0].contents.join("\n").contains(ids[0]));
            if first == "image1" {
                assert_eq!(result.draft.unwrap().lines[0].reference_use_ids, ids);
                assert!(result.final_prompt.is_some());
                assert!(result.expression_review_resolved.is_none());
                assert_eq!(completer.calls.len(), 1);
            } else {
                assert!(result.draft.is_none());
                assert!(result.final_prompt.is_some());
                assert_eq!(completer.calls.len(), 1);
            }
        }
    }
}


#[test]
fn standalone_keeps_frozen_numbers_without_reference_analysis() {
    use bgx_prompt_optimize::video_run::STAGE_REFERENCE;

    let mut request = optimize_case(
        "generic", 1, "multi_image_to_video", &["img-a", "img-c"],
        vec![image_row("img-a", 1), image_row("img-c", 3)],
    );
    let source = "人物按图 1，赤脚走三步后回头。机位固定，环境按图 3。";
    request.source_text = source.into();
    request.mother_author.as_mut().unwrap().task_context["currentDraft"] = serde_json::json!(source);
    let template = serde_json::json!({
        "formatVersion": 2, "task": STAGE_REFERENCE, "kind": "request",
        "messages": [{
            "id": "user", "role": "user", "parts": [
                {"input": "taskContext", "encoding": "json"},
                {"input": "outputContract", "encoding": "json"}
            ]
        }]
    });
    request.templates.insert(
        STAGE_REFERENCE.into(),
        common::pack_task_template(STAGE_REFERENCE, &template.to_string()),
    );
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &citing_reply(&["image1", "image3"])),
    ]);
    let result = run_video_optimize(request, &mut completer).unwrap();
    assert!(completer.calls.iter().all(|call| call.step_label != STAGE_REFERENCE));
    assert!(completer.calls[0].contents.join("\n").contains(source));
    for call in &completer.calls {
        assert!(call.image_urls.is_empty());
        let sent = call.contents.join("\n");
        assert!(
            sent.contains("用户对目标画面的明确文字要求优先")
                || sent.contains("The user's explicit text takes precedence"),
            "{} must apply the common rule", call.step_label
        );
    }
    assert_eq!(schema_reference_ids(completer.calls[0].schema.as_ref().unwrap()), ["image1", "image3"]);
    assert_eq!(result.draft.unwrap().lines[0].reference_use_ids, ["img-a", "img-c"]);
}


#[test]
fn generic_keeps_voice_timbre_references_in_prose_with_no_structured_binding_offer() {
    let audio_refs = ["voice-one", "voice-two"].into_iter().enumerate().map(|(index, item_id)| {
        bgx_video_prompt_contract::inventory::ReferenceMediaInventoryItem {
            item_id: item_id.into(),
            media_kind: "reference_audio".into(),
            ordinal_within_kind: index as u32 + 1,
            audio_usage: Some("voice_timbre".into()),
            ..Default::default()
        }
    }).collect();
    let request = optimize_case(
        "generic", 1, "multi_image_to_video",
        &["voice-one", "voice-two"], audio_refs,
    );
    let draft = serde_json::json!({
        "lines": [{
            "shotId": "s1", "factIds": ["f1"], "quoteIds": [],
            "referenceUseIds": ["audio1", "audio2"],
            "text": "She walks. Use <Audio 1> for the first speaker and <Audio 2> for the second speaker."
        }],
        "conflicts": [], "speakerVoiceBindings": []
    });
    let mut completer = RecordingCompleter::new(vec![
        round_reply(MOTHER_AUTHOR_REPLY, &draft.to_string()),
    ]);
    let result = run_video_optimize(request, &mut completer).unwrap();
    let expression = &completer.calls[0];
    let payload = expression.contents.iter().find_map(|text| {
        let value = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>().next()?.ok()?;
        value.get("speakerVoiceBinding")?;
        Some(value)
    }).expect("expression payload");
    assert!(payload["speakerVoiceBinding"].is_null());
    let references = payload_references(expression);
    assert_eq!(reference_identity(&references), [("audio1".into(), 1), ("audio2".into(), 2)]);
    assert!(references.iter().all(|item| item["audioUsage"] == "voice_timbre"));
    assert_eq!(expression.schema.as_ref().unwrap()["properties"]["artifacts"]["properties"]["expression"]["properties"]["speakerVoiceBindings"]["maxItems"], 0);
    assert!(result.rejected.is_none());
    let prompt = result.final_prompt.expect("compiled prompt");
    assert!(prompt.contains("<Audio 1>") && prompt.contains("<Audio 2>"));
}

fn round_reply(mother: &str, expression: &str) -> Result<TextReply, OptimizeError> {
    let mother: serde_json::Value = serde_json::from_str(mother).unwrap();
    let expression: serde_json::Value = serde_json::from_str(expression).unwrap();
    let body = expression.pointer("/lines/0/text")
        .or_else(|| expression.get("final_prompt"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("An actor crosses the room.");
    ok_reply(&serde_json::json!({
        "body": body, "passed": false, "continue": false, "feedback": "",
        "artifacts": {"mother": mother, "expression": expression},
    }).to_string(), "stop")
}

#[test]
fn returned_mother_contains_expression_expansion_after_serialization() {
    use serde_json::{from_str, from_value, json, to_value, Value};
    let mut request = optimize_case("generic", 1, "text_to_video", &[], vec![]);
    let original = mother();
    request.existing_mother = Some(original.clone());
    request.mother_author = None;
    request.expansion_policy = Some(from_value(json!({
        "mode":"allow", "userInstructions":"",
        "sources":[{"sourceId":"method:content:test","role":"content","stableId":"user:test",
            "packageDigest":"test","declaration":"allow","resourceRefs":[],"ruleText":"Describe the camera."}]
    })).unwrap());
    let mut expression: Value = from_str(VALID_EXPRESSION_REPLY).unwrap();
    expression["proposedFacts"] = json!([{"factId":"new-camera","shotId":"s1","kind":"camera",
        "semanticSlot":"camera","polarity":"positive","text":"The camera rises.","entityRefIds":[],"sourceRef":"method:content:test"}]);
    expression["lines"][0]["factIds"] = json!(["f1","new-camera"]);
    expression["lines"][0]["text"] = json!("She walks. The camera rises.");
    let mut model = RecordingCompleter::new(vec![round_reply(MOTHER_AUTHOR_REPLY, &expression.to_string())]);
    let result = run_video_optimize(request, &mut model).unwrap();
    assert_eq!(result.final_prompt.as_deref(), Some("She walks. The camera rises."));
    let saved = to_value(result.mother.expect("expanded mother returned for writeback")).unwrap();
    let facts = saved["shots"][0]["facts"].as_array().unwrap();
    assert_eq!(facts.len(), original.shots[0].facts.len() + 1);
    assert_eq!(facts.last().unwrap()["text"], "The camera rises.");
    assert_eq!(facts.last().unwrap()["provenance"], "skill_expansion");
}

#[test]
fn final_round_replaces_mother_and_expression_together_even_when_unpassed() {
    let request = optimize_case("generic", 1, "text_to_video", &[], Vec::new());
    let mut first = round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY).unwrap();
    let mut review: serde_json::Value = serde_json::from_str(&first.content).unwrap();
    review["continue"] = true.into();
    review["feedback"] = "Keep the red umbrella in the next draft.".into();
    first.content = review.to_string();

    let mut mother: serde_json::Value = serde_json::from_str(MOTHER_AUTHOR_REPLY).unwrap();
    mother["shots"][0]["facts"][0]["text"] = "She holds a red umbrella.".into();
    let mut expression: serde_json::Value = serde_json::from_str(VALID_EXPRESSION_REPLY).unwrap();
    expression["lines"][0]["text"] = "She holds a red umbrella.".into();
    let mut completer = RecordingCompleter::new(vec![
        Ok(first),
        round_reply(&mother.to_string(), &expression.to_string()),
    ]);
    let result = run_video_optimize(request, &mut completer).unwrap();

    assert_eq!(completer.calls.len(), 2);
    assert!(completer.calls[1].contents.join("\n").contains("Keep the red umbrella"));
    assert_eq!(result.final_prompt.as_deref(), Some("She holds a red umbrella."));
    assert_eq!(result.mother.unwrap().shots[0].facts[0].text, "She holds a red umbrella.");
}

#[test]
fn capacity_is_decided_from_the_first_reply_across_content_methods() {
    use bgx_prompt_optimize::capacity::{CapacityContext, SegmentContext, ESTIMATION_GUIDE};
    use serde_json::{json, Value};
    let proposal = json!({
        "requiredSec":21, "userSpecified":false,"reason":"两人需要时间读信并作答",
        "handoffStates":["信在桌上","读完来信","两人告别"],
        "segments":[{"title":"读信","durationSec":11,"beats":"甲说：“这封信是你的。”"},
                    {"title":"告别","durationSec":10,"beats":"乙说：“明早见。”"}]
    });
    for (current,required,specified,expected,keep,level) in [
        (10.,9,false,"fits",0,""),(5.,10,false,"extend",10,""),
        (15.,15,false,"fits",0,""),(15.,16,false,"split",16,"normal"),
        (10.,21,false,"split",21,"normal"),(20.,18,false,"split",20,"normal"),
        (10.,42,false,"split",30,"heavy"),(10.,25,true,"userSpecified",0,"")
    ] {
        for mode in ["action-fight-prompt","dialogue-content","no-content","project-existing"] {
            let mut request=optimize_case("generic",1,"text_to_video",&[],vec![]);
            if !matches!(mode,"no-content"|"project-existing") {
                let mut content=format_method();
                content.stable_id=mode.into();
                request.content_method=Some(content);
            }
            if mode=="project-existing" {
                request.existing_mother=Some(mother());
                request.mother_author=None;
            }
            request.capacity=Some(CapacityContext{current_sec:current,split_sec:15,heavy_sec:30,decision_of_task_id:None,segment:None});
            let mut reply=round_reply(MOTHER_AUTHOR_REPLY,VALID_EXPRESSION_REPLY).unwrap();
            let mut body:Value=serde_json::from_str(&reply.content).unwrap();
            body["artifacts"]["capacity"]=proposal.clone();
            if expected != "split" {
                let capacity = body["artifacts"]["capacity"].as_object_mut().unwrap();
                capacity.remove("segments");
                capacity.remove("handoffStates");
            }
            body["artifacts"]["capacity"]["requiredSec"]=json!(required);
            body["artifacts"]["capacity"]["userSpecified"]=json!(specified);
            reply.content=body.to_string();
            let mut model=RecordingCompleter::new(vec![Ok(reply)]);
            let result=run_video_optimize(request,&mut model).unwrap();
            assert!(model.calls[0].schema.as_ref().unwrap().pointer("/properties/artifacts/properties/capacity").is_some());
            let verdict=result.optimization.capacity.unwrap();
            assert_eq!(verdict["verdict"],expected);
            assert_eq!(result.final_prompt.is_none(),matches!(expected,"extend"|"split"));
            if expected=="split" {
                assert_eq!(verdict["level"],level);
                assert_eq!(verdict["keepSingleSec"].as_f64(),Some(keep as f64));
            } else if expected=="extend" { assert_eq!(verdict["extendToSec"],keep); }
        }
    }
    let base=CapacityContext{current_sec:8.,split_sec:15,heavy_sec:30,decision_of_task_id:None,segment:None};
    for bad in [json!({"requiredSec":21}),json!({"requiredSec":21,"segments":[],"handoffStates":[]}),{
        let mut v=proposal.clone();v["segments"][0]["durationSec"]=json!(16);v
    },{
        let mut v=proposal.clone();v["handoffStates"]=json!(["桌上"]);v
    }] { assert_eq!(base.verdict(&bad)["verdict"],"splitInvalid"); }
    for invalid in [Value::Null,json!({"requiredSec":0}),json!({"requiredSec":5.5})] {
        assert_eq!(base.verdict(&invalid)["verdict"],"missing");
    }
    for (decided,segment,verdict) in [
        (None,None,"missing"),(Some("task-1".into()),None,"decided"),
        (None,Some(SegmentContext{index:1,total:2,start_state:"开门".into(),end_state:"落座".into()}),"decided"),
    ]{
        let mut request=optimize_case("generic",1,"text_to_video",&[],vec![]);
        request.capacity=Some(CapacityContext{decision_of_task_id:decided,segment,..base.clone()});
        let mut model=RecordingCompleter::new(vec![round_reply(MOTHER_AUTHOR_REPLY,VALID_EXPRESSION_REPLY)]);
        let result=run_video_optimize(request,&mut model).unwrap();
        assert_eq!(result.optimization.capacity.unwrap()["verdict"],verdict);
        assert!(result.final_prompt.is_some());
        assert_eq!(model.calls[0].schema.as_ref().unwrap().pointer("/properties/artifacts/properties/capacity").is_some(),verdict=="missing");
    }
    assert!(!ESTIMATION_GUIDE.contains("回合") && !ESTIMATION_GUIDE.contains("招式"));
}

#[test]
fn external_round_contract_and_draft_are_sent_once() {
    use bgx_prompt_optimize::template::{freeze_from_files, pack_rules, Language};
    use bgx_prompt_optimize::video_run::ROUND_TEMPLATE;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../bgx-internal-prompts/resources/internal-prompt-skills");
    let paths = [
        "video-optimize-round-v3/request.json", "video-optimize-round-v3/policy.json",
        "video-optimize-round-v3/source-units.zh.md", "video-optimize-round-v3/content.zh.md", "video-optimize-round-v3/round.zh.md", "video-optimize-round-v3/capacity.zh.md",
        "shared/request-guidance.zh.md",
        "shared/context-heading.zh.md", "shared/output-heading.zh.md",
        "video-expression/SKILL.md", "video-content-optimize/SKILL.md",
    ];
    let files = paths.into_iter().map(|path|
        (path.to_owned(), std::fs::read_to_string(root.join(path)).unwrap())
    ).collect();
    let rules = pack_rules(&freeze_from_files(Language::Zh, &[ROUND_TEMPLATE], &files).unwrap()).unwrap();
    let unique = "UNIQUE_SOURCE__687";
    let mut request = optimize_case("generic", 1, "text_to_video", &[], Vec::new());
    request.source_text = unique.into();
    request.mother_author.as_mut().unwrap().task_context = serde_json::json!({
        "currentDraft": unique, "frozenSource": {"originalText": unique},
    });
    request.templates.insert(ROUND_TEMPLATE.into(), rules);
    let mut completer = RecordingCompleter::new(vec![round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY)]);
    let result = run_video_optimize(request, &mut completer).unwrap();
    assert!(result.final_prompt.is_some());
    assert_eq!(completer.calls.len(), 1);
    let call = &completer.calls[0];
    let outbound = call.contents.join("\n");
    let declared = call.contents.last().unwrap().lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|v| Some(v) == call.schema.as_ref()).count();
    assert_eq!(declared, 1);
    assert_eq!(outbound.matches(unique).count(), 1);
    assert_eq!(outbound.matches("\"required\":[\"body\",\"passed\",\"continue\",\"feedback\"]").count(), 1);
    assert_eq!(outbound.matches("# 本次请求的共同约定").count(), 1);
    assert!(!outbound.contains("outputTokenBudget"));
}

#[test]
fn incomplete_first_round_json_retries_within_declared_budget() {
    use bgx_prompt_optimize::template::{freeze_from_files, pack_rules, Language};
    use bgx_prompt_optimize::video_run::ROUND_TEMPLATE;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../bgx-internal-prompts/resources/internal-prompt-skills");
    let paths = [
        "video-optimize-round-v3/request.json", "video-optimize-round-v3/policy.json",
        "video-optimize-round-v3/source-units.zh.md", "video-optimize-round-v3/content.zh.md", "video-optimize-round-v3/round.zh.md", "video-optimize-round-v3/capacity.zh.md",
        "shared/request-guidance.zh.md",
        "shared/context-heading.zh.md", "shared/output-heading.zh.md",
        "video-expression/SKILL.md", "video-content-optimize/SKILL.md",
    ];
    let files = paths.into_iter().map(|path|
        (path.to_owned(), std::fs::read_to_string(root.join(path)).unwrap())
    ).collect();
    let rules = pack_rules(&freeze_from_files(Language::Zh, &[ROUND_TEMPLATE], &files).unwrap()).unwrap();
    let mut request = optimize_case("generic", 1, "text_to_video", &[], Vec::new());
    request.templates.insert(ROUND_TEMPLATE.into(), rules);
    let valid = round_reply(MOTHER_AUTHOR_REPLY, VALID_EXPRESSION_REPLY).unwrap();
    let mut truncated = valid.content.clone();
    truncated.pop();
    assert!(serde_json::from_str::<serde_json::Value>(&truncated).is_err());
    let mut completer = RecordingCompleter::new(vec![
        ok_reply(&truncated, "stop"),
        Ok(valid),
    ]);
    let result = run_video_optimize(request, &mut completer).expect("second round supplies a complete object");
    assert!(result.final_prompt.is_some());
    assert_eq!(completer.calls.len(), 2);
    let second = completer.calls[1].contents.join("\n");
    assert!(!second.contains("上一轮回复不是完整可解析的 JSON 对象"));
}

#[test]
fn single_body_across_every_target_and_mode() {
    use bgx_prompt_optimize::template::{freeze_from_files, pack_rules, Language};
    use bgx_prompt_optimize::video_run::ROUND_TEMPLATE;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../bgx-internal-prompts/resources/internal-prompt-skills");
    let paths = [
        "video-optimize-round-v3/request.json",
        "video-optimize-round-v3/policy.json",
        "video-optimize-round-v3/source-units.zh.md", "video-optimize-round-v3/content.zh.md",
        "video-optimize-round-v3/round.zh.md",
        "video-optimize-round-v3/capacity.zh.md",
        "shared/request-guidance.zh.md",
        "shared/context-heading.zh.md",
        "shared/output-heading.zh.md",
        "video-expression/SKILL.md",
        "video-content-optimize/SKILL.md",
    ];
    let files = paths
        .into_iter()
        .map(|path| {
            (
                path.to_owned(),
                std::fs::read_to_string(root.join(path)).unwrap(),
            )
        })
        .collect();
    let rules =
        pack_rules(&freeze_from_files(Language::Zh, &[ROUND_TEMPLATE], &files).unwrap()).unwrap();

    let old_task = "video-optimize-round-v2";
    let old_files = paths
        .into_iter()
        .filter(|path| !path.ends_with("/content.zh.md") && !path.ends_with("/source-units.zh.md"))
        .map(|path| {
            let path = path.replace(ROUND_TEMPLATE, old_task);
            let data = std::fs::read_to_string(root.join(&path)).unwrap();
            (path, data)
        })
        .collect();
    let old_rules =
        pack_rules(&freeze_from_files(Language::Zh, &[old_task], &old_files).unwrap()).unwrap();
    let mut baseline = [0usize; 2];
    let registry = bgx_prompt_optimize::production_registry().unwrap();
    let mut cases = 0;
    let mut directions = 0;
    let mut bytes = [0usize; 2];
    for target in registry.identities() {
        let name = target
            .default_method_name
            .unwrap_or("ltx-2-5-prompt-writing");
        let method_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources/builtin-agent-skills")
            .join(name);
        let body_method =
            std::fs::read_to_string(method_dir.join("references/video-body.md")).unwrap();
        let mut resources = BTreeMap::new();
        for path in [
            "SKILL.md",
            "references/video-body.md",
            "references/video-cites.json",
        ] {
            resources.insert(
                path.to_owned(),
                std::fs::read(method_dir.join(path)).unwrap(),
            );
        }
        let skill = FrozenSkillBytes {
            stable_id: format!("builtin:{name}"),
            package_digest: bgx_agent_skills_core::digest::package_digest(
                resources.iter().map(|(p, b)| (p.as_str(), b.as_slice())),
            ),
            body: String::from_utf8(resources["SKILL.md"].clone()).unwrap(),
            resources,
        };
        let mode = target
            .input_modes
            .iter()
            .find(|m| m.required_media == ["reference_image"])
            .or_else(|| {
                target
                    .input_modes
                    .iter()
                    .find(|m| m.required_media == ["first_frame"])
            })
            .unwrap();

        if target.profile_id == "kling" {
            // V06. Exercise resource changes and rollback in a single process.
            for (language, marker) in [(Language::Zh, "变更样本"), (Language::En, "changed-rule")]
            {
                let mut changed = files.clone();
                let suffix = format!(".{}.md", language.key());
                for path in paths {
                    let path = path.replace(".zh.md", &suffix);
                    let path =
                        if language.key() == "en" && path == "video-content-optimize/SKILL.md" {
                            "video-content-optimize/prompts/method.en.md".to_owned()
                        } else {
                            path
                        };
                    if path.starts_with("video-expression/") {
                        continue;
                    }
                    changed.insert(
                        path.clone(),
                        std::fs::read_to_string(root.join(path)).unwrap(),
                    );
                }
                changed
                    .get_mut(&format!("{ROUND_TEMPLATE}/round{suffix}"))
                    .unwrap()
                    .push_str(marker);
                let updated =
                    pack_rules(&freeze_from_files(language, &[ROUND_TEMPLATE], &changed).unwrap())
                        .unwrap();
                for (template, label) in [
                    (&updated, "@image_{n}"),
                    (&updated, "#asset{n}"),
                    (&updated, "bad"),
                    (&rules, "@image_{n}"),
                ] {
                    let mut request = optimize_case(
                        "kling",
                        target.profile_version,
                        mode.id,
                        &["a"],
                        vec![image_row("a", 1)],
                    );
                    let mut method = skill.clone();
                    let file = method
                        .resources
                        .get_mut("references/video-cites.json")
                        .unwrap();
                    *file = String::from_utf8(file.clone())
                        .unwrap()
                        .replace("@image_{n}", label)
                        .into_bytes();
                    method.package_digest = bgx_agent_skills_core::digest::package_digest(
                        method
                            .resources
                            .iter()
                            .map(|(p, b)| (p.as_str(), b.as_slice())),
                    );
                    request.method.package_digest = method.package_digest.clone();
                    request.method.stable_id = method.stable_id.clone();
                    request.format_method = method;
                    request
                        .templates
                        .insert(ROUND_TEMPLATE.into(), template.clone());
                    let mut model = RecordingCompleter::new(vec![ok_reply(
                        r#"{"body":"  保持原文  ","passed":true,"continue":false,"feedback":""}"#,
                        "stop",
                    )]);
                    let result = run_video_optimize(request, &mut model);
                    if label == "bad" {
                        assert!(result.is_err() && model.calls.is_empty());
                        continue;
                    }
                    assert_eq!(
                        result.unwrap().final_prompt.as_deref(),
                        Some("  保持原文  ")
                    );
                    let sent = model.calls[0].contents.join("\n");
                    assert_eq!(sent.contains(marker), std::ptr::eq(template, &updated));
                    assert!(sent.contains(&label.replace("{n}", "1")));
                }
            }
        }
        if target.profile_id == "kling" {
            // Reproduce a dual selection with both the host ledger and frozen
            // skill. Include the actual official digest when host inputs exist.
            let mut methods = vec![(skill.clone(), true)];
            let mut custom = skill.clone();
            custom.stable_id = "custom:other".into();
            custom.body = format!("{}\n---\n\nCUSTOM_ACTION_RULE", skill.body.split_once("\n---\n").unwrap().0);
            custom.resources =
                BTreeMap::from([("SKILL.md".into(), custom.body.as_bytes().to_vec())]);
            custom.package_digest = bgx_agent_skills_core::digest::package_digest(
                custom
                    .resources
                    .iter()
                    .map(|(p, b)| (p.as_str(), b.as_slice())),
            );
            methods.push((custom, false));
            if let Some(dir) = std::env::var_os("BGX_VIDEO_HOST_SKILLS") {
                let name = "kling-multi-reference-content";
                let body = std::fs::read_to_string(
                    std::path::PathBuf::from(dir).join(name).join("SKILL.md"),
                )
                .unwrap();
                let package_digest =
                    bgx_agent_skills_core::digest::package_digest([("SKILL.md", body.as_bytes())]);
                methods.push((
                    FrozenSkillBytes {
                        stable_id: format!("builtin:{name}"),
                        package_digest,
                        body,
                        resources: BTreeMap::new(),
                    },
                    true,
                ));
            }
            for (content, covered) in methods {
                for same in [true, false] {
                    let mut request = optimize_case(
                        "kling",
                        target.profile_version,
                        mode.id,
                        &["asset"],
                        vec![image_row("asset", 1)],
                    );
                    let original = "FULL_DRAFT_A\r\nFULL_DRAFT_B";
                    let change = "CHANGE_ONLY_ONCE";
                    request.source_text = original.into();
                    request.change_request = Some(change.into());
                    request.mother_author.as_mut().unwrap().task_context = serde_json::json!({
                       "currentDraft":original, "changeRequest": change,
                       "skillPolicy":{"method":{"body":content.body,"packageDigest":content.package_digest,"resources":[]}},
                       "frozenSource":{"originalText":original,"sourceUnits":[
                          {"unitId":"F1","kind":"raw_source","text":"FULL_DRAFT_A\r\n"},
                          {"unitId":"F2","kind":"raw_source","text":if same {"FULL_DRAFT_B"} else {"UNIQUE_SOURCE_B"}}
                       ]}
                    });
                    request.method.stable_id = skill.stable_id.clone();
                    request.method.package_digest = skill.package_digest.clone();
                    request.format_method = skill.clone();
                    request
                        .templates
                        .insert(ROUND_TEMPLATE.into(), rules.clone());
                    request.content_method = Some(content.clone());
                    let mut model = RecordingCompleter::new(vec![ok_reply(
                        r#"{"body":"稿","passed":true,"continue":false,"feedback":""}"#,
                        "stop",
                    )]);
                    run_video_optimize(request, &mut model).unwrap();
                    assert_eq!(model.calls.len(), 1);
                    let out = model.calls[0].contents.join("\n");
                    assert_eq!(out.matches(change).count(), 1);
                    assert_eq!(out.matches("FULL_DRAFT_B").count(), 1);
                    assert_eq!(
                        out.matches("currentDraftLine\":").count(),
                        if same { 2 } else { 0 }
                    );
                    assert_eq!(out.contains("UNIQUE_SOURCE_B"), !same);
                    assert_eq!(out.matches(body_method.lines().next().unwrap()).count(), 1);
                    assert_eq!(
                        out.matches("CUSTOM_ACTION_RULE").count(),
                        usize::from(!covered)
                    );
                    assert!(!out.contains("谁动，镜头怎么动"));
                    assert!(!out.contains("目标格式需要的章节留给后一步组织"));
                    eprintln!(
                        "dual selection {} covered={covered}, raw lines shared={same}",
                        content.stable_id
                    );
                }
            }
        }
        for source in registry.identities() {
            let folder = source
                .default_method_name
                .unwrap_or("ltx-2-5-prompt-writing");
            let file = method_dir
                .parent()
                .unwrap()
                .join(folder)
                .join("references/video-cites.json");
            let syntax: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            let tag = syntax["templates"]["image"]
                .as_str()
                .unwrap_or("第一张图")
                .replace("{n}", "1");
            let original = format!("甲的外貌参考{tag}，右手抬起，低声说“别动”。乙没有转身。");
            for bound in [false, true] {
                let mut row = image_row("asset", 1);
                row.media_kind = mode.required_media[0].to_string();
                row.label = "甲定妆".into();
                let mut request = optimize_case(
                    target.profile_id,
                    target.profile_version,
                    mode.id,
                    &["asset"],
                    vec![row],
                );
                request.source_text = original.clone();
                let mut ledger = serde_json::json!({"currentDraft":original,"outputShotId":"s1"});
                if bound {
                    ledger["references"] = serde_json::json!([{"itemId":"asset","mediaKind":mode.required_media[0],"ordinalWithinKind":1,"subjectId":"subject-A"}]);
                }
                let mut old = optimize_case(
                    target.profile_id,
                    target.profile_version,
                    mode.id,
                    &["asset"],
                    request.reference_inventory.clone(),
                );
                old.source_text = original.clone();
                old.mother_author.as_mut().unwrap().task_context = ledger.clone();
                old.format_method = skill.clone();
                old.method.package_digest = skill.package_digest.clone();
                old.method.stable_id = skill.stable_id.clone();
                old.templates.insert(old_task.into(), old_rules.clone());
                let mut before = RecordingCompleter::new(vec![ok_reply(
                    r#"{"body":"交付稿","continue":false,"passed":true,"feedback":""}"#,
                    "stop",
                )]);
                run_video_optimize(old, &mut before).unwrap();
                assert_eq!(before.calls.len(), 1);
                baseline[usize::from(bound)] += before.calls[0].contents.join("\n").len();
                request.mother_author.as_mut().unwrap().task_context = ledger;
                request.format_method = skill.clone();
                request.method.package_digest = skill.package_digest.clone();
                request.method.stable_id = skill.stable_id.clone();
                request
                    .templates
                    .insert(ROUND_TEMPLATE.into(), rules.clone());
                let mut model = RecordingCompleter::new(vec![ok_reply(
                    r#"{"body":"交付稿","continue":false,"passed":true,"feedback":""}"#,
                    "stop",
                )]);
                let mut expected = String::from("交付稿");
                if let (true, Some(dir)) = (bound, std::env::var_os("BGX_VIDEO_SYNTHETIC_REPLAY")) {
                    let file = std::path::PathBuf::from(dir)
                        .join(format!("{}-{}.reply", source.profile_id, target.profile_id));
                    if file.exists() {
                        let response = std::fs::read_to_string(file).unwrap();
                        let first = response.trim_start().strip_prefix(r#"{"body":"#);
                        expected = if let Some(body) = first {
                            serde_json::Deserializer::from_str(body)
                                .into_iter::<String>()
                                .next()
                                .unwrap()
                                .unwrap()
                        } else {
                            serde_json::from_str::<serde_json::Value>(&response).unwrap()["body"]
                                .as_str()
                                .unwrap()
                                .to_owned()
                        };
                        model = RecordingCompleter::new(vec![ok_reply(&response, "stop")]);
                        eprintln!("replay {} to {}", source.profile_id, target.profile_id);
                    }
                }
                let result = run_video_optimize(request, &mut model).unwrap();
                assert_eq!(result.readable_prompt().as_deref(), Some(expected.as_str()));
                assert_eq!(model.calls.len(), 1);
                let out = model.calls[0].contents.join("\n");
                assert_eq!(out.matches(&original).count(), 1);
                let task: serde_json::Value =
                    serde_json::from_str(out.lines().last().unwrap()).unwrap();
                assert_eq!(task["contentContext"]["currentDraft"], original);
                let row = &task["expressionContext"]["references"][0];
                match (source.profile_id, target.profile_id) {
                    ("kling", "seedance") => assert_eq!(row["targetLabel"], "图片1"),
                    ("seedance", "kling") => assert_eq!(row["targetLabel"], "@image_1"),
                    _ => {}
                }

                assert_eq!(out.matches("subject-A").count(), usize::from(bound));
                assert!(!out.contains("bgx-max-model-requests"));
                bytes[usize::from(bound)] += out.len();
                if bound {
                    if let Some(dir) = std::env::var_os("BGX_VIDEO_SYNTHETIC_EXPORT") {
                        let path = std::path::PathBuf::from(dir)
                            .join(format!("{}-{}.json", source.profile_id, target.profile_id));
                        let messages:Vec<_>=model.calls[0].contents.iter().enumerate().map(|(i,text)|serde_json::json!({
                            "role":if i+1==model.calls[0].contents.len(){"user"}else{"system"},"content":text
                        })).collect();
                        std::fs::write(path, serde_json::to_vec(&messages).unwrap()).unwrap();
                    }
                }
            }
            directions += 1;
        }
        for mode in target.input_modes {
            let ids: Vec<_> = (0..mode.required_media.len())
                .map(|i| format!("asset-{i}"))
                .collect();
            let keys: Vec<_> = ids.iter().map(String::as_str).collect();
            let rows: Vec<_> = mode
                .required_media
                .iter()
                .zip(&ids)
                .map(|(kind, id)| {
                    let mut row = image_row(id, 1);
                    row.media_kind = kind.to_string();
                    row
                })
                .collect();

            let body = "  甲说：“别动”。🙂  ";
            let mut expression: serde_json::Value =
                serde_json::from_str(VALID_EXPRESSION_REPLY).unwrap();
            expression["lines"][0]
                .as_object_mut()
                .unwrap()
                .remove("text");
            expression["lines"][0]["paragraph"] = 1.into();
            let mut reply = serde_json::json!({"body":body,"passed":true,"continue":false,"feedback":"",
                "artifacts":{"mother":serde_json::from_str::<serde_json::Value>(MOTHER_AUTHOR_REPLY).unwrap(),"expression":expression}});
            for valid in [true, false] {
                if !valid {
                    reply["artifacts"]["expression"]["lines"][0]["text"] = "wrong copy".into();
                }
                let mut model = RecordingCompleter::new(vec![ok_reply(&reply.to_string(), "stop")]);
                let mut request = optimize_case(
                    target.profile_id,
                    target.profile_version,
                    mode.id,
                    &keys,
                    rows.clone(),
                );
                request.format_method = skill.clone();
                request.method.package_digest = skill.package_digest.clone();
                request.method.stable_id = skill.stable_id.clone();
                request
                    .templates
                    .insert(ROUND_TEMPLATE.into(), rules.clone());
                let out = run_video_optimize(request, &mut model).unwrap();
                assert_eq!(out.final_prompt.as_deref(), Some(body));
                assert_eq!(out.draft.is_some(), valid, "{}", target.key());
                assert_eq!(model.calls.len(), 1);
                let outbound = model.calls[0].contents.join("\n");
                assert_eq!(
                    outbound
                        .matches(body_method.lines().next().unwrap())
                        .count(),
                    1
                );
                assert!(!outbound.contains("bgx-max-model-requests"));
                let item = &model.calls[0].schema.as_ref().unwrap()["properties"]["artifacts"]
                    ["properties"]["expression"]["properties"]["lines"]["items"];
                assert!(item["properties"].get("text").is_none());
                assert_eq!(item["properties"]["paragraph"]["minimum"], 1);
            }
            cases += 1;
        }
    }
    assert_eq!(cases, 45);
    assert_eq!(directions, 49);
    eprintln!("49 directions, rendered UTF-8 bytes (pasted / bound) v2 {baseline:?} v3 {bytes:?}");
}

mod video_output {
    use super::*;
    use bgx_prompt_optimize::capacity::CapacityContext;
    use bgx_prompt_optimize::optimization::OptimizationInput;
    use bgx_prompt_optimize::template::{freeze_from_files, pack_rules, Language};
    use bgx_prompt_optimize::video_run::{run_video_rewrite, REWRITE_TEMPLATE, ROUND_TEMPLATE};
    use serde_json::{json, Value};

    fn rules(lang: Language, task: &str) -> FrozenSkillBytes {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../bgx-internal-prompts/resources/internal-prompt-skills");
        let mut files = BTreeMap::new();
        for dir in [task, "shared", "video-optimize-round-v2"] {
            for entry in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                if path.is_file() {
                    let name = path.file_name().unwrap().to_str().unwrap();
                    files.insert(format!("{dir}/{name}"), std::fs::read_to_string(path).unwrap());
                }
            }
        }
        pack_rules(&freeze_from_files(lang, &[task], &files).unwrap()).unwrap()
    }

    fn assert_wire(call: &common::CapturedCall, limit: Option<u64>) {
        let schema = call.schema.as_ref().unwrap();
        let body = &schema["properties"]["body"];
        assert_eq!(body["type"], "string");
        assert_eq!(body.get("maxLength"), limit.map(Value::from).as_ref());
        let messages = call.contents.join("\n");
        assert_eq!(messages.matches(&schema.to_string()).count(), 1);
        assert!(messages.contains("maxLength"));
        assert!(schema.pointer("/properties/artifacts/properties/body").is_none());
    }

    #[test]
    fn rewrite_applies_the_operation_limit_each_round_without_truncating_or_retrying() {
        let skill = format_method();
        for lang in [Language::Zh, Language::En] {
            let template = rules(lang, REWRITE_TEMPLATE);
            for (limit, count) in [(None, 9052), (Some(8000), 7999), (Some(8000), 8000),
                                   (Some(8000), 8001), (Some(8000), 8946), (Some(37), 38)] {
                let mut body = String::from("  🐻中e\u{301}\r\n");
                body.push_str(&"a".repeat(count - body.chars().count() - 1));
                body.push(' ');
                let replies = [true, false].map(|again| ok_reply(&json!({
                    "body": body, "passed": !again, "continue": again, "feedback": ""
                }).to_string(), "stop"));
                let mut model = RecordingCompleter::new(replies.into());
                let result = run_video_rewrite(
                    OptimizationInput { source: "New draft", instruction: "", target: None, skill: Some(&skill) },
                    &template, true, None, limit, &mut model,
                ).unwrap();
                assert_eq!(result.body, body);
                assert_eq!(model.calls.len(), 2);
                for call in &model.calls {
                    assert_wire(call, limit);
                    assert!(call.schema.as_ref().unwrap()["properties"].get("artifacts").is_none());
                }
            }
        }
    }

    fn h3_request(lang: Language) -> VideoOptimizeRequest {
        let ids = (1..=10).map(|i| format!("asset-{i}")).collect::<Vec<_>>();
        let keys = ids.iter().map(String::as_str).collect::<Vec<_>>();
        let rows = ids.iter().enumerate().map(|(i, id)| {
            let mut row = image_row(id, i as u32 + 1);
            if i < 2 {
                row.label = "same actor".into();
            }
            row
        }).collect();
        let mut request = optimize_case("h3", 1, "multi_image_to_video", &keys, rows);
        request.templates.insert(ROUND_TEMPLATE.into(), rules(lang, ROUND_TEMPLATE));
        request.capacity = Some(CapacityContext {
            current_sec: 15., split_sec: 15, heavy_sec: 30, decision_of_task_id: None, segment: None,
        });
        request.prompt_max_chars = Some(8000);
        request.source_text = "15s. The guide from <Picture 1> and <Picture 2> says “出发！”".into();
        request.mother_author.as_mut().unwrap().task_context = json!({"currentDraft":request.source_text});
        request
    }

    fn h3_reply() -> Value {
        let mut facts = Vec::new();
        let mut lines = Vec::new();
        let mut paragraphs = Vec::new();
        for i in 1..=32 {
            let text = match i {
                1 => "  The guide from <Picture 1> and <Picture 2> says “出发！”  ".to_owned(),
                3..=10 => format!("Pass <Picture {i}>."),
                _ => "Continue walking.".to_owned(),
            };
            paragraphs.push(text.clone());
            let mut ids = vec![format!("f{i}")];
            if i <= 16 {
                ids.push(format!("f{}", i + 32));
            }
            for id in &ids {
                facts.push(json!({"factId":id,"kind":"action","text":text,"sourceUnitIds":["u1"]}));
            }
            let mut line = json!({"paragraph":i,"shotId":"s1","factIds":ids});
            if i == 1 {
                line["referenceUseIds"] = json!(["image1","image2"]);
            } else if (3..=10).contains(&i) {
                line["referenceUseIds"] = json!([format!("image{i}")]);
            }
            lines.push(line);
        }
        json!({
            "body": paragraphs.join("\r\n\r\n"), "passed":true,"continue":false,"feedback":"",
            "artifacts":{
                "capacity":{"userSpecified":true,"requiredSec":15,"reason":"User specified."},
                "mother":{"shots":[{"shotId":"s1","facts":facts}]},
                "expression":{"lines":lines,"conflicts":[]}
            }
        })
    }

    #[test]
    fn compact_h3_response_keeps_all_facts_and_relations() {
        for lang in [Language::Zh, Language::En] {
            let reply = h3_reply();
            let mut first = reply.clone();
            first["continue"] = true.into();
            let mut model = RecordingCompleter::new(vec![
                ok_reply(&first.to_string(), "stop"),
                ok_reply(&reply.to_string(), "stop"),
            ]);
            let result = run_video_optimize(h3_request(lang), &mut model).unwrap();
            assert_eq!(result.final_prompt.as_deref(), reply["body"].as_str());
            assert_eq!(result.optimization.capacity.unwrap()["verdict"], "userSpecified");
            assert_eq!(result.mother.unwrap().shots[0].facts.len(), 48);
            let draft = result.draft.unwrap();
            assert_eq!(draft.lines.len(), 32);
            assert_eq!(draft.lines[0].reference_use_ids, ["asset-1", "asset-2"]);
            assert_eq!(draft.lines.iter().flat_map(|line| &line.fact_ids).count(), 48);
            assert_eq!(draft.lines.iter().flat_map(|line| &line.reference_use_ids).count(), 10);
            assert!(draft.lines.iter().all(|line| line.quote_ids.is_empty()));
            assert_eq!(model.calls.len(), 2);
            for call in &model.calls {
                assert_wire(call, Some(8000));
                let messages = call.contents.join("\n");
                for marker in ["userSpecified", "handoffStates", "quoteIds", "f1"] {
                    assert!(messages.contains(marker), "{marker}");
                }
            }
            assert!(model.calls[1].contents.join("\n").contains("previousBody"));
        }
    }

    #[test]
    fn misplaced_artifacts_or_invalid_relations_keep_only_the_editable_body() {
        for case in ["proposedFacts", "speakerVoiceBindings", "paragraph", "missing"] {
            let mut reply = h3_reply();
            match case {
                "paragraph" => reply["artifacts"]["expression"]["lines"][0]["paragraph"] = 2.into(),
                "missing" => reply["artifacts"]["mother"] = Value::Null,
                extra => reply["artifacts"][extra] = json!([]),
            }
            let mut model = RecordingCompleter::new(vec![ok_reply(&reply.to_string(), "stop")]);
            let result = run_video_optimize(h3_request(Language::Zh), &mut model).unwrap();
            assert_eq!(result.final_prompt.as_deref(), reply["body"].as_str());
            assert!(result.mother.is_none() && result.draft.is_none(), "{case}");
            assert_eq!(model.calls.len(), 1);
        }
    }

    #[test]
    fn only_projected_prompt_has_a_limit_when_markers_change_the_final_length() {
        for lang in [Language::Zh, Language::En] {
            let mut request = h3_request(lang);
            request.prompt_max_chars = None;
            request.projected_prompt_max_chars = Some(207);
            let mut model = RecordingCompleter::new(vec![ok_reply(&h3_reply().to_string(), "stop")]);
            let result = run_video_optimize(request, &mut model).unwrap();
            assert!(result.final_prompt.unwrap().chars().count() > 207);
            assert_eq!(model.calls.len(), 1);
            assert_wire(&model.calls[0], None);
            let context = model.calls[0].contents.last().unwrap().lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .find(|v| v.get("expressionContext").is_some()).unwrap();
            assert_eq!(context["expressionContext"]["projectedPromptMaxChars"], 207);
        }

        let mut request = h3_request(Language::Zh);
        request.projected_prompt_max_chars = Some(123);
        let mut model = RecordingCompleter::new(vec![]);
        assert!(run_video_optimize(request, &mut model).is_err());
        assert!(model.calls.is_empty());
    }

    #[test]
    fn zero_limit_is_distinct_from_an_unbounded_operation() {
        let mut model = RecordingCompleter::new(vec![]);
        let mut request = h3_request(Language::Zh);
        request.prompt_max_chars = Some(0);
        assert!(run_video_optimize(request, &mut model).is_err());
        assert!(model.calls.is_empty());

        let mut request = h3_request(Language::En);
        request.prompt_max_chars = None;
        let mut model = RecordingCompleter::new(vec![ok_reply(&h3_reply().to_string(), "stop")]);
        run_video_optimize(request, &mut model).unwrap();
        assert_wire(&model.calls[0], None);
    }
}
