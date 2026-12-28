//! Choose the skill reference files one video prompt request actually sends.
//! The frozen package stays complete for digest checks. Only this subset is model-facing.

pub fn select_format_resource_refs(
    available: &[String],
    input_mode: &str,
    selection_is_custom: bool,
    projector_mode_refs: &[String],
) -> Vec<String> {
    let has = |name: &str| available.iter().any(|path| path == name);
    if selection_is_custom {
        let manual = if is_reference_mode(input_mode) {
            "references/manual-ref-en.md"
        } else {
            "references/manual-base-en.md"
        };
        let has_dedicated = if is_reference_mode(input_mode) {
            has("references/lines-en.md") && has("references/ref-lines-en.md")
        } else {
            has("references/lines-en.md")
        };
        if has(manual) && (has_dedicated || projector_mode_refs.is_empty()) {
            return vec![manual.to_string()];
        }
    }
    let picked: Vec<String> = projector_mode_refs
        .iter()
        .filter(|path| path.as_str() != crate::prompt_format::LANGUAGE_RESOURCE && has(path))
        .cloned()
        .collect();
    if !picked.is_empty() {
        return picked;
    }
    if has("references/classic.md") && has("references/omni.md") {
        return Vec::new();
    }
    if package_is_split(available) {
        if !selection_is_custom && has("references/base-en.txt") {
            let mut refs = vec!["references/base-en.txt".to_string()];
            if is_reference_mode(input_mode) && has("references/ref-en.txt") {
                refs.push("references/ref-en.txt".to_string());
            }
            return refs;
        }
        if has("references/modes.md") {
            return vec!["references/modes.md".to_string()];
        }
        return Vec::new();
    }
    let mut refs: Vec<String> = available
        .iter()
        .filter(|path| {
            path.starts_with("references/")
                && path.as_str() != "references/prompt-format-rules.v1.json"
                && !path.ends_with(".json")
        })
        .cloned()
        .collect();
    refs.sort();
    refs
}

fn is_reference_mode(input_mode: &str) -> bool {
    matches!(input_mode, "reference_to_video" | "multi_image_to_video")
}

fn package_is_split(available: &[String]) -> bool {
    available.iter().any(|path| {
        path == "references/lines-en.md"
            || path == "references/manual-base-en.md"
            || path.contains("/mode-")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn dedicated_h3_sends_lines_and_ref2va_adds_the_reference_guide() {
        let available = names(&[
            "references/lines-en.md",
            "references/ref-lines-en.md",
            "references/manual-base-en.md",
            "references/manual-ref-en.md",
            "references/base-en.txt",
            "references/prompt-format-rules.v1.json",
        ]);
        let base = names(&["references/lines-en.md"]);
        assert_eq!(
            select_format_resource_refs(&available, "text_to_video", false, &base),
            base
        );
        let reference = names(&["references/lines-en.md", "references/ref-lines-en.md"]);
        assert_eq!(
            select_format_resource_refs(&available, "reference_to_video", false, &reference),
            reference
        );
    }

    #[test]
    fn custom_h3_sends_only_the_manual_for_that_mode() {
        let available = names(&[
            "references/lines-en.md",
            "references/ref-lines-en.md",
            "references/manual-base-en.md",
            "references/manual-ref-en.md",
        ]);
        let lines = names(&["references/lines-en.md"]);
        assert_eq!(
            select_format_resource_refs(&available, "text_to_video", true, &lines),
            names(&["references/manual-base-en.md"])
        );
        assert_eq!(
            select_format_resource_refs(&available, "multi_image_to_video", true, &Vec::new()),
            names(&["references/manual-ref-en.md"])
        );
    }

    #[test]
    fn fixture_bindings_do_not_mix_and_seedance_keeps_one_mode() {
        let fixture = names(&["references/classic.md", "references/omni.md"]);
        assert_eq!(
            select_format_resource_refs(&fixture, "text_to_video", false, &names(&["references/classic.md"])),
            names(&["references/classic.md"])
        );
        assert!(select_format_resource_refs(&fixture, "text_to_video", false, &[]).is_empty());
        let seedance = names(&[
            "references/mode-text.md",
            "references/mode-frame.md",
            "references/mode-reference.md",
            "references/modes.md",
        ]);
        assert_eq!(
            select_format_resource_refs(&seedance, "text_to_video", false, &names(&["references/mode-text.md"])),
            names(&["references/mode-text.md"])
        );
        assert_eq!(
            select_format_resource_refs(&names(&["references/modes.md"]), "text_to_video", false, &names(&["references/mode-text.md"])),
            names(&["references/modes.md"])
        );
    }
}
