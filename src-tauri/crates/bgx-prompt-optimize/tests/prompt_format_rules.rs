use bgx_prompt_optimize::prompt_format::{
    inspect, resolve, FormatStatus, MediaCounts, Profile, Target,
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
