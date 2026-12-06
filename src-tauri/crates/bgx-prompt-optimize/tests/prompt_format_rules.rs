use bgx_prompt_optimize::prompt_format::{
    inspect, resolve, submission_status, FormatStatus, MediaCounts, Profile, Target,
};
use serde_json::json;

fn profile(id: &str, precise: bool) -> Profile {
    let selector = if precise {
        json!({"canonicalTargetId": "adapter-model", "adapterId": "adapter", "operationId": "generate"})
    } else {
        json!({"canonicalTargetId": "vendor-model", "providerKind": "vendor", "modelIds": ["model", "alias"]})
    };
    Profile::parse(
        &serde_json::to_vec(&json!({
            "schemaVersion": 1, "profileId": id, "skillId": "method",
            "targets": [selector], "modes": [{
                "modes": ["reference"], "mediaSyntax": "h3",
                "descriptionLanguages": "english", "timeNotation": "secondsLabels"
            }],
            "fixtures": [{"mode": "reference", "media": {"images": 1, "videos": 0, "audio": 0},
              "prompt": "A cyclist enters the room.", "source": "Method", "expected": "match"}]
        }))
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn stable_operation_precedes_model_alias_and_equal_priority_conflicts_are_unknown() {
    let generic = profile("general", false);
    let exact = profile("precise", true);
    let collision = profile("conflict", true);
    let mut target = Target {
        provider_kind: "vendor".into(),
        model_id: Some("alias".into()),
        adapter_id: Some("adapter".into()),
        operation_id: Some("generate".into()),
        mode: "reference".into(),
        ..Default::default()
    };
    assert_eq!(
        resolve([&generic, &exact], &target).unwrap().0.profile_id,
        "precise"
    );
    assert!(resolve([&generic, &exact, &collision], &target).is_none());
    target.operation_id = Some("other".into());
    assert_eq!(
        resolve([&generic, &exact], &target).unwrap().0.profile_id,
        "general"
    );
    target.mode = "other".into();
    assert!(resolve([&generic, &exact], &target).is_none());
    assert!(Profile::parse(br#"{"schemaVersion":2}"#).is_none());
}

#[test]
fn references_dialogue_and_machine_timecodes_are_checked_independently() {
    let profile = profile("test", true);
    let rules = profile.rules("reference").unwrap();
    let media = MediaCounts {
        images: 1,
        ..Default::default()
    };
    use FormatStatus::*;
    for (prompt, status) in [
        (
            "The actor from <Picture 1> speaks: “现在三秒后转身”.",
            Match,
        ),
        ("The actor from @图1 turns three seconds later.", Match),
        (
            "The actor from <Picture 2> turns three seconds later.",
            Suggest,
        ),
        ("[00:03] The actor starts walking across the room.", Suggest),
        ("穿红衣的人沿街奔跑，三秒后转身。", Suggest),
        ("“三秒后转身。”", Unknown),
    ] {
        assert_eq!(inspect(rules, prompt, media), status, "{prompt}");
    }
    assert_eq!(
        submission_status(rules, "穿红衣的人沿街奔跑，三秒后转身。", media, false),
        Match
    );
    assert_eq!(submission_status(rules, "改红。", media, false), Unknown);
    assert_eq!(
        submission_status(rules, "<Picture 2>", media, false),
        Suggest
    );
}

#[test]
fn workflow_digest_and_operation_mode_are_checked_against_the_registered_route() {
    let digest = "a".repeat(64);
    let source = json!({
        "schemaVersion": 1, "profileId": "mapped", "skillId": "method",
        "targets": [
            {"canonicalTargetId": "known-workflow", "providerKind": "comfy",
             "modes": ["first-frame"], "workflowDigests": [digest.clone()]},
            {"canonicalTargetId": "adapter-first-frame", "adapterId": "adapter",
             "operationId": "first-frame", "modes": ["references"], "ruleMode": "first-frame"}
        ],
        "modes": [{"modes": ["first-frame"], "mediaSyntax": "h3",
            "descriptionLanguages": "english", "timeNotation": "secondsLabels"}],
        "fixtures": [{"mode": "first-frame", "media": {"images": 1, "videos": 0, "audio": 0},
            "prompt": "A cyclist enters the room.", "source": "Method", "expected": "match"}]
    });
    let profile = Profile::parse(&serde_json::to_vec(&source).unwrap()).unwrap();
    let mut target = Target {
        provider_kind: "comfy".into(),
        workflow_id: Some("library-assigned-id".into()),
        workflow_digest: Some(digest),
        mode: "first-frame".into(),
        ..Default::default()
    };
    assert_eq!(
        resolve([&profile], &target).unwrap().1.canonical_target_id,
        "known-workflow"
    );
    target.workflow_digest = Some("b".repeat(64));
    assert!(resolve([&profile], &target).is_none());
    target.adapter_id = Some("adapter".into());
    target.operation_id = Some("first-frame".into());
    assert!(resolve([&profile], &target).is_none());
    target.mode = "references".into();
    let (_, selector, rules) = resolve([&profile], &target).unwrap();
    assert_eq!(selector.canonical_target_id, "adapter-first-frame");
    assert_eq!(rules.modes, ["first-frame"]);
}

fn draft_profile(sections: &[&str], time: &str) -> Profile {
    Profile::parse(
        &serde_json::to_vec(&json!({
            "schemaVersion": 1, "profileId": "video", "skillId": "method",
            "targets": [{"canonicalTargetId": "adapter-model", "adapterId": "adapter", "operationId": "generate"}],
            "modes": [{
                "modes": ["reference"], "mediaSyntax": "h3",
                "descriptionLanguages": "english", "timeNotation": time, "sections": sections
            }],
            "fixtures": [{"mode": "reference", "media": {"images": 1, "videos": 0, "audio": 0},
              "prompt": "A cyclist enters the room.", "source": "Method", "expected": "match"}]
        }))
        .unwrap(),
    )
    .unwrap()
}

fn three_sections(body: &str) -> String {
    format!(
        "<integrated_multimodal_description>\n{body}\n</integrated_multimodal_description>\n<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n<non_diegetic_music>\nN/A\n</non_diegetic_music>"
    )
}

#[test]
fn submission_asks_only_for_a_confirmed_format_error() {
    let profile = draft_profile(
        &[
            "integrated_multimodal_description",
            "overall_soundscape",
            "non_diegetic_music",
        ],
        "secondsLabels",
    );
    let rules = profile.rules("reference").unwrap();
    let one = MediaCounts { images: 1, ..Default::default() };
    let spoken = three_sections(
        "The dancer in a 深海蓝色 coat sits and says <d>[Chinese] 她轻声说 [00:03] 再见</d>.",
    );
    assert_eq!(inspect(rules, &spoken, one), FormatStatus::Suggest);
    assert_eq!(submission_status(rules, &spoken, one, true), FormatStatus::Match);
    assert_eq!(
        submission_status(
            rules,
            &three_sections("The dancer says “[00:03]” and then sits down in the blue chair."),
            one,
            true,
        ),
        FormatStatus::Match
    );
    assert_eq!(
        submission_status(
            rules,
            &three_sections("[00:03] The dancer sits down in the blue chair."),
            one,
            true,
        ),
        FormatStatus::Suggest
    );
    let quoted_title = "<d>integrated_multimodal_description: 她轻声说</d>\n<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n<non_diegetic_music>\nN/A\n</non_diegetic_music>";
    assert_eq!(submission_status(rules, quoted_title, one, true), FormatStatus::Suggest);
    let missing = spoken.replace("<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n", "");
    assert_eq!(submission_status(rules, &missing, one, true), FormatStatus::Suggest);
    let swapped = spoken.replace(
        "<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n<non_diegetic_music>\nN/A\n</non_diegetic_music>",
        "<non_diegetic_music>\nN/A\n</non_diegetic_music>\n<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>",
    );
    assert_eq!(submission_status(rules, &swapped, one, true), FormatStatus::Suggest);
    let colon = "integrated_multimodal_description: The dancer sits and says <d>[Chinese] 再见</d>.\noverall_soundscape: Rain falls against the windows.\nnon_diegetic_music: N/A";
    assert_eq!(submission_status(rules, colon, one, true), FormatStatus::Match);
    let inside = three_sections("Keep the actor in <d><Picture 2></d> and the room unchanged.");
    assert_eq!(submission_status(rules, &inside, one, true), FormatStatus::Match);
    assert_eq!(submission_status(rules, &inside, one, false), FormatStatus::Suggest);
    let broken = three_sections("The dancer says <d>[Chinese] 再见");
    assert_eq!(submission_status(rules, &broken, one, true), FormatStatus::Suggest);
    assert_eq!(submission_status(rules, &broken, one, false), FormatStatus::Match);
    let open_time = draft_profile(&[], "unrestricted");
    let open_rules = open_time.rules("reference").unwrap();
    assert_eq!(
        submission_status(open_rules, "[00:03] The dancer sits down in the blue chair.", one, true),
        FormatStatus::Match
    );
    let referenced = three_sections("The dancer from <Picture 1> sits down in the blue chair.");
    assert_eq!(submission_status(rules, &referenced, one, true), FormatStatus::Match);
    assert_eq!(
        submission_status(rules, &referenced, MediaCounts::default(), true),
        FormatStatus::Suggest
    );

    let six = draft_profile(
        &[
            "subject_definitions",
            "summary",
            "retention_analysis",
            "detailed_description",
            "overall_soundscape",
            "non_diegetic_music",
        ],
        "secondsLabels",
    );
    let six_rules = six.rules("reference").unwrap();
    let six_prompt = "\
subject_definitions: The dancer from <Picture 1>.
summary: She sits down.
retention_analysis: The room stays as shown.
detailed_description: She says <d>[Chinese] 她轻声说再见</d> and remains seated.
overall_soundscape: Rain falls against the windows.
non_diegetic_music: N/A";
    assert_eq!(inspect(six_rules, six_prompt, one), FormatStatus::Suggest);
    assert_eq!(submission_status(six_rules, six_prompt, one, true), FormatStatus::Match);
}
