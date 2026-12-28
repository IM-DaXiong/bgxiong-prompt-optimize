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
        submission_status(
            rules,
            "穿红衣的人沿街奔跑，三秒后转身。",
            media,
            false,
            None
        ),
        Match
    );
    assert_eq!(
        submission_status(rules, "改红。", media, false, None),
        Unknown
    );
    assert_eq!(
        submission_status(rules, "<Picture 2>", media, false, None),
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
fn submission_without_language_policy_checks_only_structure() {
    let profile = draft_profile(
        &[
            "integrated_multimodal_description",
            "overall_soundscape",
            "non_diegetic_music",
        ],
        "secondsLabels",
    );
    let rules = profile.rules("reference").unwrap();
    let one = MediaCounts {
        images: 1,
        ..Default::default()
    };
    let spoken = three_sections(
        "The dancer in a 深海蓝色 coat sits and says <d>[Chinese] 她轻声说 [00:03] 再见</d>.",
    );
    assert_eq!(inspect(rules, &spoken, one), FormatStatus::Suggest);
    assert_eq!(
        submission_status(rules, &spoken, one, true, None),
        FormatStatus::Match
    );
    assert_eq!(
        submission_status(
            rules,
            &three_sections("The dancer says “[00:03]” and then sits down in the blue chair."),
            one,
            true,
            None,
        ),
        FormatStatus::Match
    );
    assert_eq!(
        submission_status(
            rules,
            &three_sections("[00:03] The dancer sits down in the blue chair."),
            one,
            true,
            None,
        ),
        FormatStatus::Suggest
    );
    let quoted_title = "<d>integrated_multimodal_description: 她轻声说</d>\n<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n<non_diegetic_music>\nN/A\n</non_diegetic_music>";
    assert_eq!(
        submission_status(rules, quoted_title, one, true, None),
        FormatStatus::Suggest
    );
    let missing = spoken.replace(
        "<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n",
        "",
    );
    assert_eq!(
        submission_status(rules, &missing, one, true, None),
        FormatStatus::Suggest
    );
    let swapped = spoken.replace(
        "<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>\n<non_diegetic_music>\nN/A\n</non_diegetic_music>",
        "<non_diegetic_music>\nN/A\n</non_diegetic_music>\n<overall_soundscape>\nRain falls against the windows.\n</overall_soundscape>",
    );
    assert_eq!(
        submission_status(rules, &swapped, one, true, None),
        FormatStatus::Suggest
    );
    let colon = "integrated_multimodal_description: The dancer sits and says <d>[Chinese] 再见</d>.\noverall_soundscape: Rain falls against the windows.\nnon_diegetic_music: N/A";
    assert_eq!(
        submission_status(rules, colon, one, true, None),
        FormatStatus::Match
    );
    let inside = three_sections("Keep the actor in <d><Picture 2></d> and the room unchanged.");
    assert_eq!(
        submission_status(rules, &inside, one, true, None),
        FormatStatus::Match
    );
    assert_eq!(
        submission_status(rules, &inside, one, false, None),
        FormatStatus::Suggest
    );
    let broken = three_sections("The dancer says <d>[Chinese] 再见");
    assert_eq!(
        submission_status(rules, &broken, one, true, None),
        FormatStatus::Suggest
    );
    assert_eq!(
        submission_status(rules, &broken, one, false, None),
        FormatStatus::Match
    );
    let open_time = draft_profile(&[], "unrestricted");
    let open_rules = open_time.rules("reference").unwrap();
    assert_eq!(
        submission_status(
            open_rules,
            "[00:03] The dancer sits down in the blue chair.",
            one,
            true,
            None
        ),
        FormatStatus::Match
    );
    let referenced = three_sections("The dancer from <Picture 1> sits down in the blue chair.");
    assert_eq!(
        submission_status(rules, &referenced, one, true, None),
        FormatStatus::Match
    );
    assert_eq!(
        submission_status(rules, &referenced, MediaCounts::default(), true, None),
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
    assert_eq!(
        submission_status(six_rules, six_prompt, one, true, None),
        FormatStatus::Match
    );
}

#[test]
fn language_policy_boundaries_and_exemptions() {
    use bgx_prompt_optimize::prompt_format::{submission_details, LanguagePolicy};
    use FormatStatus::*;
    let profile = draft_profile(&["summary", "sound"], "secondsLabels");
    let rules = profile.rules("reference").unwrap();
    let check =
        json!({"modes":["reference"],"sections":["summary"],"minHan":12,"minHanPercent":40});
    let parse = |checks| {
        LanguagePolicy::parse(
            &serde_json::to_vec(&json!({"schemaVersion":1,"profileId":"video","checks":checks}))
                .unwrap(),
            &profile,
        )
    };
    assert!(parse(json!([])).unwrap().for_mode("reference").is_none());
    assert!(parse(json!([check, check])).is_none());
    for (k, v) in [
        ("minHan", json!(true)),
        ("minHan", json!(0)),
        ("minHan", json!(4294967296u64)),
        ("minHanPercent", json!(101)),
        ("modes", json!([])),
        ("sections", json!(["bad"])),
        ("extra", json!(1)),
    ] {
        let mut bad = check.clone();
        bad[k] = v;
        assert!(parse(json!([bad])).is_none());
    }
    let policy = parse(json!([check])).unwrap();
    let enabled = policy.for_mode("reference");
    let media = MediaCounts {
        images: 5,
        ..Default::default()
    };
    for (h, l, expected) in [
        (11, 20, Match),
        (12, 31, Match),
        (12, 30, Suggest),
        (13, 30, Suggest),
    ] {
        let text=format!("summary: Shot 2 19s <Picture 5> @图1 {}{} <d>[Chinese] 中文</d> “台词”\nsound: 中文内容不参与计数", "中".repeat(h),"a".repeat(l-h));
        assert_eq!(
            submission_details(rules, &text, media, true, enabled),
            (expected, Some((h as u64, l as u64)))
        );
        assert_eq!(submission_status(rules, &text, media, true, None), Match);
    }
    let open = "summary: 中文描述中文描述中文描述中文描述\nsound: Quiet “未闭合";
    assert_eq!(submission_status(rules, open, media, true, enabled), Unknown);
    assert_eq!(submission_status(rules, open, media, true, None), Unknown);
    for (body, status) in [
        ("中文描述中文描述中文描述中文描述", Suggest),
        ("An actor 深海蓝色 <d>中文对白中文对白中文对白</d>", Match),
        // An open quote before a required header hides that header. Structure still wins.
        ("An actor “中文未闭合", Suggest),
        ("Text <d>broken", Suggest),
        ("<Picture 6>", Suggest),
    ] {
        let text = format!("<summary>\n{body}\n</summary>\n<sound>\nQuiet ambience.");
        assert_eq!(
            submission_status(rules, &text, media, true, enabled),
            status
        );
    }
}
