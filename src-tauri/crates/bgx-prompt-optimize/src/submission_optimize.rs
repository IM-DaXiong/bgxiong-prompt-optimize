//! One text request for an ephemeral prompt, independent of workspace writeback.
use serde_json::{json, Value};

use crate::error::{error_codes, OptimizeError};
use crate::image_job::compose_selected_method;
use crate::prompt_format::{MediaCounts, Target};
use crate::text_port::{no_cancel, TextCall, TextImageCountPolicy, TextMessage};
use crate::FrozenSkillBytes;

pub fn submission_call(
    original: &str,
    target: &Target,
    media: MediaCounts,
    skill: &FrozenSkillBytes,
) -> Result<TextCall, OptimizeError> {
    let method = compose_selected_method(skill)?;
    let instruction = "按选定 Skill 为当前生成目标整理提示词。保留原稿事实、对白、歌词、画面文字和事件时序。素材编号仅用实际绑定。返回可直接发送给生成模型的提示词正文，保留方法要求的章节格式。只返回正文。";
    Ok(TextCall {
        messages: vec![
            TextMessage {
                role: "system".into(),
                content: json!(format!("{instruction}\n\n{method}")),
            },
            TextMessage {
                role: "user".into(),
                content: json!(json!({
                    "originalPrompt": original,
                    "target": target,
                    "boundMedia": media,
                })
                .to_string()),
            },
        ],
        json_mode: false,
        schema: None,
        step_label: "generation-prompt-optimize".into(),
        check_cancel: no_cancel,
        image_count_policy: TextImageCountPolicy::ModelCapability,
    })
}

/// Prefer explicit body fields. Never use an error envelope or a list of IDs as prose.
pub fn extract_prompt_body(raw: &str) -> Option<String> {
    let text = raw.trim();
    let text = text
        .strip_prefix("```")
        .and_then(|body| body.split_once('\n'))
        .and_then(|(_, body)| body.trim_end().strip_suffix("```"))
        .map_or(text, str::trim);
    match serde_json::from_str::<Value>(text) {
        Ok(Value::String(text)) => readable(&text).map(str::to_owned),
        Ok(Value::Object(fields)) => {
            if fields.contains_key("error") || fields.get("success") == Some(&Value::Bool(false)) {
                return None;
            }
            for key in [
                "finalPrompt",
                "final_prompt",
                "optimizedPrompt",
                "rewritten_prompt",
                "prompt",
            ] {
                if let Some(body) = fields.get(key).and_then(Value::as_str).and_then(readable) {
                    return Some(body.to_owned());
                }
            }
            let lines = fields.get("lines")?.as_array()?;
            let body = lines
                .iter()
                .filter_map(|line| line.get("text")?.as_str().and_then(readable))
                .collect::<Vec<_>>()
                .join("\n");
            readable(&body).map(str::to_owned)
        }
        Err(_) if !text.starts_with(['{', '[', '"', '`']) => readable(text).map(str::to_owned),
        _ => None,
    }
}

fn readable(text: &str) -> Option<&str> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if !["http/", "<html", "<!doctype"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        && text.chars().any(char::is_alphabetic)
        && !text.split_whitespace().all(|word| {
            let word = word.trim_matches(|ch: char| matches!(ch, ',' | ';'));
            word.len() == 36 && word.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        })
    {
        Some(text)
    } else {
        None
    }
}

pub fn submission_body(raw: &str) -> Result<String, OptimizeError> {
    extract_prompt_body(raw).ok_or_else(|| {
        OptimizeError::new(
            error_codes::IMAGE_PROMPT_OUTPUT_INVALID,
            "优化服务未返回提示词正文",
        )
    })
}
