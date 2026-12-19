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
    profile: &str,
) -> Result<Option<Declaration>, OptimizeError> {
    let Some(bytes) = skill.resources.get(CITES) else {
        if skill.resources.contains_key(METHOD) {
            return Err(invalid());
        }
        return Ok(None);
    };
    let d: Declaration = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if d.schema_version != 1
        || d.profile != profile
        || d.templates.iter().any(|(kind, t)| {
            let literal = t.replace("{n}", "");
            !matches!(kind.as_str(), "image" | "video" | "audio")
                || t.len() > 80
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

pub fn cite_templates(
    skill: &FrozenSkillBytes,
    profile: &str,
) -> Result<Option<BTreeMap<String, String>>, OptimizeError> {
    Ok(declaration(skill, profile)?.map(|d| d.templates))
}

pub(super) fn prepare(
    request: &VideoOptimizeRequest,
    target: &VideoPromptTargetSnapshot,
    refs: &[VideoReferenceItem],
    ctx: &mut Value,
    content: &mut Option<Value>,
) -> Result<(), OptimizeError> {
    let skill = &request.format_method;
    let profile = format!("{}@{}", target.profile_id, target.profile_version);
    let decl = declaration(skill, &profile)?;
    if let Some(d) = &decl {
        let method = skill
            .resources
            .get(METHOD)
            .and_then(|v| std::str::from_utf8(v).ok())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(invalid)?;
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
            if covered || method.get("body").is_some() {
                method.remove("body");
                if covered {
                    method.remove("resources");
                }
            }
        }
        ctx["contentMethod"] = if covered {
            Value::Null
        } else {
            json!(crate::image_job::compose_selected_method_filtered(
                c,
                Some(&BTreeSet::new())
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
    Ok(())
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
