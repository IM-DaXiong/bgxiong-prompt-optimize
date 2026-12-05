use bgx_prompt_optimize::prompt_format::{MediaCounts, Target};
use bgx_prompt_optimize::optimization::OptimizationInput;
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
    let (call, frozen) = OptimizationInput {
        source: "Use image one.",
        instruction: "Optimize for generation.",
        target: Some((&target, MediaCounts { images: 1, ..Default::default() })),
        skill: Some(&skill),
    }.into_call().unwrap();
    assert_eq!(frozen, Some(&skill));
    assert_eq!(call.step_label, "prompt-optimize");
    assert!(call.schema.is_none());
    assert!(!call.messages[0].content.as_str().unwrap().contains(body));
    let input: serde_json::Value =
        serde_json::from_str(call.messages[1].content.as_str().unwrap()).unwrap();
    assert_eq!(input["originalPrompt"], "Use image one.");
    assert_eq!(input["selectedMethod"], body);
    assert_eq!(input["target"]["mode"], "reference");
    assert_eq!(input["boundMedia"]["images"], 1);
}
