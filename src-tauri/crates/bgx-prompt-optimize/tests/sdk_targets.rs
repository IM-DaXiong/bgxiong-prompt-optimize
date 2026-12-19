use bgx_prompt_optimize::sdk::{target_catalog, TargetKind};

#[test]
fn public_targets_use_registered_text_modes_and_exact_method_bindings() {
    let catalog = target_catalog().expect("registered prompt targets");
    let videos: Vec<_> = catalog
        .iter()
        .filter(|target| target.kind == TargetKind::Video)
        .collect();
    assert_eq!(videos.len(), 7);
    assert!(videos
        .iter()
        .all(|target| target.input_modes == ["text_to_video"]));
    let ltx = videos
        .iter()
        .find(|target| target.target_id == "video/ltx@1")
        .unwrap();
    assert_eq!(ltx.method_id.as_deref(), Some("ltx-2-5-prompt-writing"));
    let image = catalog
        .iter()
        .find(|target| target.target_id == "image/qwen-image-2.1")
        .unwrap();
    assert_eq!(
        image.method_id.as_deref(),
        Some("qwen-image-2-1-prompt-writing")
    );
}

#[test]
fn all_workflow_modes_have_matching_catalog_and_compiler_entries() {
    use bgx_prompt_optimize::{compiler_registry, production_registry};
    use std::collections::BTreeSet;
    let workflows: serde_json::Value = serde_json::from_str(include_str!(
        "../../../resources/video-prompt-adapters/workflow-projections.json"
    )).unwrap();
    let profiles = production_registry().unwrap();
    let compilers = compiler_registry().unwrap();
    let choices = workflows["choices"].as_array().unwrap();
    assert_eq!(choices.len(), profiles.identities().len());
    assert_eq!(choices.len(), compilers.identities().len());
    let mut seen = BTreeSet::new();
    for choice in choices {
        let d = &choice["descriptor"];
        let id = d["profileId"].as_str().unwrap();
        let version = d["version"].as_u64().unwrap();
        assert!(seen.insert((id, version)));
        let profile = profiles.require(id, version).unwrap();
        let compiler = compilers.projector(id, version).unwrap().identity();
        let modes: BTreeSet<_> = d["inputModes"].as_array().unwrap().iter()
            .map(|v| v.as_str().unwrap()).collect();
        assert_eq!(modes, profile.input_modes.iter().map(|m| m.id).collect(), "{id}");
        assert_eq!(modes, compiler.input_modes.iter().map(String::as_str).collect(), "{id}");
    }
    assert!(!profiles.supports_input_mode("kling", 1, "video_extend"));
    assert!(profiles.require("kling", 2).is_err());
}
