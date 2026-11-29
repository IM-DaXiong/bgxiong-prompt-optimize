use bgx_prompt_optimize::prompt_format::{MediaCounts, Target};
use bgx_prompt_optimize::submission_optimize::{submission_body, submission_call};
use bgx_prompt_optimize::FrozenSkillBytes;

#[test]
fn frozen_skill_target_and_numbered_media_are_sent_as_one_body_request() {
    let body = "Keep image numbers and dialogue.";
    let skill = FrozenSkillBytes {
        stable_id: "builtin:test".into(),
        package_digest: bgx_agent_skills_core::digest::package_digest([(
            "SKILL.md",
            body.as_bytes(),
        )]),
        body: body.into(),
        resources: Default::default(),
    };
    let target = Target {
        provider_kind: "native".into(),
        mode: "reference".into(),
        ..Default::default()
    };
    let call = submission_call(
        "Use image one.",
        &target,
        MediaCounts {
            images: 1,
            ..Default::default()
        },
        &skill,
    )
    .unwrap();
    assert_eq!(call.step_label, "generation-prompt-optimize");
    assert!(call.schema.is_none());
    assert!(call.messages[0].content.as_str().unwrap().contains(body));
    let input: serde_json::Value =
        serde_json::from_str(call.messages[1].content.as_str().unwrap()).unwrap();
    assert_eq!(input["originalPrompt"], "Use image one.");
    assert_eq!(input["target"]["mode"], "reference");
    assert_eq!(input["boundMedia"]["images"], 1);
}

#[test]
fn readable_body_survives_extra_fields_and_nonstandard_wrappers() {
    for (raw, body) in [
        ("参考图中的角色转身。", "参考图中的角色转身。"),
        (
            r#"{"final_prompt":"A clock turns.","score":0}"#,
            "A clock turns.",
        ),
        (
            r#"{"lines":[{"text":"A bell rings."},{"text":"A clock turns."}]}"#,
            "A bell rings.\nA clock turns.",
        ),
    ] {
        assert_eq!(submission_body(raw).unwrap(), body);
    }
    for raw in [
        "",
        r#"{"error":"denied"}"#,
        r#"["image1","shot2"]"#,
        "74b95d32-74e7-4959-94f2-34bf8aa3a831",
    ] {
        assert!(submission_body(raw).is_err());
    }
}
