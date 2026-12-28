//! Single-body model contract. Never compile prose from the relation rows.
use super::*;
use crate::video_job::VideoReferenceItem;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Declaration {
    schema_version: u32,
    profile: String,
    templates: BTreeMap<String, String>,
    image_includes_frames: bool,
    covers_content: Option<String>,
    covers_content_digest: Option<String>,
}

fn invalid() -> OptimizeError {
    OptimizeError::new(
        error_codes::INTERNAL_PROMPT_CONFIG,
        "视频提示词方法与当前目标不匹配或缺少单稿规则，请更新创作方法。",
    )
}

const CITES: &str = "references/video-cites.json";
const METHOD: &str = "references/video-body.md";

fn declaration(
    skill: &FrozenSkillBytes,
    profile: Option<&str>,
) -> Result<Option<Declaration>, OptimizeError> {
    let Some(bytes) = skill.resources.get(CITES) else {
        if skill.resources.contains_key(METHOD) {
            return Err(invalid());
        }
        return Ok(None);
    };
    let d: Declaration = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if d.schema_version != 1
        || d.profile.trim().is_empty()
        || profile.is_some_and(|expected| d.profile != expected)
        || d.templates.iter().any(|(kind, t)| {
            let literal = t.replace("{n}", "");
            !matches!(kind.as_str(), "image" | "video" | "audio")
                || t.encode_utf16().count() > 128
                || t.trim_start().starts_with("{n}")
                || t.matches("{n}").count() != 1
                || literal.trim().is_empty()
                || literal.contains(['{', '}'])
                || literal.chars().any(char::is_control)
        })
        || d.templates.values().collect::<BTreeSet<_>>().len() != d.templates.len()
    {
        return Err(invalid());
    }
    Ok(Some(d))
}

fn body_method(skill: &FrozenSkillBytes) -> Result<&str, OptimizeError> {
    skill.resources.get(METHOD)
        .and_then(|v| std::str::from_utf8(v).ok())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)
}

// Canvas rewrites already resolved the frozen method against the adapter operation.
// Only the declared single-body contract belongs in this request.
pub(super) fn rewrite_method(skill: &FrozenSkillBytes) -> Result<String, OptimizeError> {
    if skill.stable_id.starts_with("builtin:") {
        crate::skill_material::verify_method_digest(skill)?;
        if let Some(d) = declaration(skill, None)? {
            return Ok(json!({
                "formatMethod": body_method(skill)?,
                "citeTemplates": d.templates,
                "imageIncludesFrames": d.image_includes_frames,
            }).to_string());
        }
    }
    crate::image_job::compose_selected_method(skill)
}

// An explicit format choice owns its notation, even on another video model.
// The target still determines input capabilities. Automatic choices must match it.
fn selected_declaration(
    skill: &FrozenSkillBytes,
    profile: &str,
    selection: &VideoPromptSelectionKind,
) -> Result<Option<Declaration>, OptimizeError> {
    let expected = match selection {
        VideoPromptSelectionKind::TargetDefault => Some(profile),
        VideoPromptSelectionKind::Custom => None,
    };
    let result = declaration(skill, expected)?;
    if result.is_some() {
        body_method(skill)?;
    }
    Ok(result)
}

pub fn selected_cite_templates(
    skill: &FrozenSkillBytes,
    profile: &str,
    selection: &VideoPromptSelectionKind,
) -> Result<Option<BTreeMap<String, String>>, OptimizeError> {
    Ok(selected_declaration(skill, profile, selection)?.map(|d| d.templates))
}

pub fn cite_templates(
    skill: &FrozenSkillBytes,
    profile: &str,
) -> Result<Option<BTreeMap<String, String>>, OptimizeError> {
    Ok(declaration(skill, Some(profile))?.map(|d| d.templates))
}

/// Compress only the host's lossless raw line split. Keep unit identities,
/// scope and all divergent text (including normalized or span sources).
pub(super) fn share_draft_lines(context: &mut Value) -> bool {
    let Some(draft) = context
        .pointer("/contentContext/currentDraft")
        .and_then(Value::as_str)
    else {
        return false;
    };
    let path = "/contentContext/frozenSource/sourceUnits";
    let Some(units) = context.pointer(path).and_then(Value::as_array) else {
        return false;
    };
    let mut lines = draft.split_inclusive('\n');
    if units.is_empty()
        || units.iter().any(|u| {
            u["kind"] != "raw_source"
                || u["text"].as_str().is_none()
                || u["text"].as_str() != lines.next()
                || u.get("currentDraftLine").is_some()
        })
        || lines.next().is_some()
    {
        return false;
    }
    for (i, unit) in context
        .pointer_mut(path)
        .unwrap()
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        unit.as_object_mut().unwrap().remove("text");
        unit["currentDraftLine"] = json!(i + 1);
    }
    true
}

const LINE_KEYS: [&str; 4] = ["kind", "origin", "shotId", "writeScope"];

/// Only project the model's copy. The source ledger and its write permissions stay frozen.
pub(super) fn compact_lines(context: &mut Value, notice_chars: usize) {
    let content = &mut context["contentContext"];
    let source = &content["frozenSource"];
    let Some(rows) = source["sourceUnits"].as_array() else {
        return;
    };
    let Some(first) = rows.first() else { return };
    if rows.len() < 2
        || rows.iter().any(|row| {
            !row["unitId"].as_str().is_some_and(|id| !id.is_empty())
                || LINE_KEYS
                    .iter()
                    .any(|key| row.get(*key).is_none() || row.get(*key) != first.get(*key))
        })
    {
        return;
    }
    let mut defaults = json!({});
    for key in LINE_KEYS {
        defaults[key] = first[key].clone();
    }
    // Each row keeps unitId and currentDraftLine. Removing the four fields
    // saves their JSON object size minus braces plus one comma.
    let fields = defaults.to_string().chars().count() - 1;
    let overhead = r#","sourceUnitDefaults":"#.len() + notice_chars + 2;
    if rows.len() * fields <= fields + 1 + overhead {
        return;
    }
    let same_policy = source["contentPolicy"].is_object()
        && source["contentPolicy"] == content["skillPolicy"]["stagePolicy"];
    let source = &mut content["frozenSource"];
    source["sourceUnitDefaults"] = defaults;
    for row in source["sourceUnits"].as_array_mut().unwrap() {
        for key in LINE_KEYS {
            row.as_object_mut().unwrap().remove(key);
        }
    }
    if same_policy {
        source.as_object_mut().unwrap().remove("contentPolicy");
    }
}

pub(super) fn omit_host_fingerprints(context: &mut Value) {
    if let Some(content) = context["contentContext"].as_object_mut() {
        for key in [
            "identityBindingFingerprint",
            "referencePlanFingerprint",
            "sourceLedgerFingerprint",
            "subjectRegistryFingerprint",
        ] {
            if content
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                content.remove(key);
            }
        }
    }
}

pub(super) fn prepare(
    request: &VideoOptimizeRequest,
    target: &VideoPromptTargetSnapshot,
    refs: &[VideoReferenceItem],
    ctx: &mut Value,
    content: &mut Option<Value>,
) -> Result<bool, OptimizeError> {
    let mut official_content = false;
    let skill = &request.format_method;
    let profile = format!("{}@{}", target.profile_id, target.profile_version);
    let decl = selected_declaration(skill, &profile, &request.method.selection_kind)?;
    // Collapse host copies by frozen item id only. An unmatched row belongs to
    // a different source scope and must not be silently discarded.
    if let Some(ledger) = content.as_mut() {
        for field in ["/skillPolicy/stagePolicy", "/frozenSource/contentPolicy"] {
            if let Some(obj) = ledger.pointer_mut(field).and_then(Value::as_object_mut) {
                obj.remove("advisoryCodes");
            }
        }
        for (pointer, key) in [("", "references"), ("/frozenSource", "referenceInventory")] {
            let Some(parent) = ledger.pointer_mut(pointer).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(rows) = parent.get(key).and_then(Value::as_array) else {
                continue;
            };
            let mut unmatched = Vec::new();
            for row in rows {
                let Some(index) = refs.iter().position(|r| {
                    row["itemId"] == r.item_id
                        && row["mediaKind"] == r.media_kind
                        && row["ordinalWithinKind"] == r.ordinal_within_kind
                }) else {
                    unmatched.push(row.clone());
                    continue;
                };
                for name in ["subjectId", "declaredEntityRef", "label", "audioUsage"] {
                    if !row[name].is_null() && ctx["references"][index][name].is_null() {
                        ctx["references"][index][name] = row[name].clone();
                    }
                }
            }
            if unmatched.is_empty() {
                parent.remove(key);
            } else {
                parent.insert(key.into(), json!(unmatched));
            }
        }
    }
    for (row, item) in ctx["references"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(refs)
    {
        if let Some(identity) = &item.declared_identity {
            row["declaredIdentity"] = identity.clone();
        }
    }
    if let Some(d) = &decl {
        let method = body_method(skill)?;
        ctx["formatMethod"] = json!(method);
        ctx["citeTemplates"] = json!(d.templates);
        let first = refs.iter().any(|r| r.media_kind == "first_frame");
        let images = refs
            .iter()
            .filter(|r| matches!(r.media_kind.as_str(), "image" | "reference_image"))
            .count();
        for (row, item) in ctx["references"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .zip(refs)
        {
            let n = item.ordinal_within_kind as usize;
            let (kind, number) = match item.media_kind.as_str() {
                "first_frame" if d.image_includes_frames => ("image", 1),
                "last_frame" if d.image_includes_frames => {
                    ("image", images + 1 + usize::from(first))
                }
                "image" | "reference_image" => {
                    ("image", n + usize::from(first && d.image_includes_frames))
                }
                "audio" | "reference_audio" => ("audio", n),
                "video" | "reference_video" => ("video", n),
                _ => continue,
            };
            if let Some(t) = d.templates.get(kind).filter(|_| number > 0) {
                row["targetLabel"] = json!(t.replace("{n}", &number.to_string()));
            }
        }
    } else if skill.stable_id.starts_with("builtin:") {
        return Err(invalid());
    }
    // Only elide the exact selected package. User-supplied instructions remain authoritative.
    if let Some(c) = &request.content_method {
        crate::skill_material::verify_method_digest(c)?;
        let covered = c.package_digest == skill.package_digest
            || decl.as_ref().is_some_and(|d| {
                d.covers_content
                    .as_deref()
                    .is_some_and(|name| c.stable_id == format!("builtin:{name}"))
                    && d.covers_content_digest.as_deref() == Some(c.package_digest.as_str())
            });
        if let Some(method) = content
            .as_mut()
            .and_then(|v| v.pointer_mut("/skillPolicy/method"))
            .and_then(Value::as_object_mut)
        {
            if method.get("packageDigest").and_then(Value::as_str)
                == Some(c.package_digest.as_str())
            {
                method.remove("body");
                if covered {
                    official_content = matches!(request.method.selection_kind, VideoPromptSelectionKind::TargetDefault)
                        && decl.is_some() && skill.stable_id.starts_with("builtin:")
                        && c.stable_id.starts_with("builtin:")
                        && method.get("stableId").and_then(Value::as_str) == Some(c.stable_id.as_str());
                    method.remove("resources");
                }
            }
        }
        ctx["contentMethod"] = if covered {
            Value::Null
        } else {
            let empty = BTreeSet::new();
            json!(crate::image_job::compose_selected_method_filtered(
                c,
                if content
                    .as_ref()
                    .and_then(|v| v.pointer("/skillPolicy/method/resources"))
                    .is_some()
                {
                    Some(&empty)
                } else {
                    None
                }
            )?)
        };
    }
    if let Some(sources) = ctx
        .pointer_mut("/expansionPolicy/sources")
        .and_then(Value::as_array_mut)
    {
        for source in sources {
            let digest = source["packageDigest"].as_str();
            if digest == Some(skill.package_digest.as_str())
                || request
                    .content_method
                    .as_ref()
                    .is_some_and(|c| digest == Some(c.package_digest.as_str()))
            {
                if let Some(obj) = source.as_object_mut() {
                    obj.remove("ruleText");
                }
            }
        }
    }
    Ok(official_content)
}

pub(super) fn relation_schema(schema: &mut Value) {
    let item = &mut schema["properties"]["expression"]["properties"]["lines"]["items"];
    item["properties"].as_object_mut().unwrap().remove("text");
    item["properties"]["paragraph"] = json!({"type":"integer","minimum":1});
    for field in item["required"].as_array_mut().unwrap() {
        if field == "text" {
            *field = json!("paragraph");
        }
    }
}

pub(super) fn relations(
    mut expression: Value,
    body: &str,
    numbers: &crate::ReferenceNumbers,
    closed: &bgx_video_prompt_contract::ProjectionClosedSet,
) -> Option<bgx_video_prompt_contract::projection::VideoPromptProjectionDraft> {
    let paragraphs: Vec<_> = body.lines().filter(|s| !s.trim().is_empty()).collect();
    let lines = expression.get_mut("lines")?.as_array_mut()?;
    if lines.len() != paragraphs.len() {
        return None;
    }
    for (index, line) in lines.iter_mut().enumerate() {
        let row = line.as_object_mut()?;
        if row.contains_key("text") || row.remove("paragraph")?.as_u64()? != (index + 1) as u64 {
            return None;
        }
        row.insert("text".into(), json!(paragraphs[index]));
    }
    crate::video_job::parse_numbered_expression_reply(
        &expression.to_string(),
        closed,
        Some(numbers),
    )
    .ok()
}

/// A normally finished reply can have an intact first field and a broken
/// auxiliary object. Read just that field without repairing JSON or trusting
/// any incomplete artifact. Never scan inside strings for the word "body".
pub(super) fn first_body(raw: &str) -> Option<String> {
    let first = raw
        .trim_start()
        .strip_prefix('{')?
        .trim_start()
        .strip_prefix(r#""body""#)?
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let mut stream = serde_json::Deserializer::from_str(first).into_iter::<String>();
    let body = stream.next()?.ok()?;
    let tail = first[stream.byte_offset()..].trim_start();
    if !tail.starts_with(',') || tail.contains(r#""body""#) || body.trim().is_empty() {
        return None;
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_format_keeps_its_own_citations_on_another_target() {
        use VideoPromptSelectionKind::{Custom, TargetDefault};
        let mut skill = FrozenSkillBytes {
            stable_id: "builtin:generic-video-prompt-writing".into(),
            package_digest: "fixture".into(),
            body: "method".into(),
            resources: BTreeMap::from([
                (METHOD.into(), b"Format this draft".to_vec()),
                (CITES.into(), br#"{"schemaVersion":1,"profile":"generic@1","templates":{},"imageIncludesFrames":false}"#.to_vec()),
            ]),
        };
        assert!(selected_cite_templates(&skill, "h3@1", &TargetDefault).is_err());
        assert!(selected_cite_templates(&skill, "h3@1", &Custom).unwrap().unwrap().is_empty());
        skill.resources.insert(CITES.into(), br#"{"schemaVersion":1,"profile":"h3@1","templates":{"audio":"<Audio {n}>"},"imageIncludesFrames":false}"#.to_vec());
        assert_eq!(selected_cite_templates(&skill, "generic@1", &Custom).unwrap().unwrap()["audio"], "<Audio {n}>");
        skill.resources.remove(METHOD);
        assert!(selected_cite_templates(&skill, "generic@1", &Custom).is_err());
        skill.resources.insert(METHOD.into(), b"Format this draft".to_vec());
        skill.resources.insert(CITES.into(), b"malformed".to_vec());
        assert!(selected_cite_templates(&skill, "generic@1", &Custom).is_err());
    }

    #[test]
    fn preserves_complete_first_field_only() {
        assert_eq!(
            first_body(r#"{"body":"甲说：\n\"别动\"","artifacts":{"#).unwrap(),
            "甲说：\n\"别动\""
        );
        for bad in [
            r#"{"body":"half"#,
            r#"{"artifacts":{"body":"wrong"}"#,
            r#"{"body":"x","body":"y","#,
            r#"{"body":" ","x":"#,
        ] {
            assert!(first_body(bad).is_none());
        }
    }
}
