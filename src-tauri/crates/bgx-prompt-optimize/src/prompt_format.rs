//! Deterministic interpretation of the prompt format attachment from an installed Skill.
use serde::{Deserialize, Serialize};

pub const RESOURCE: &str = "references/prompt-format-rules.v1.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FormatStatus {
    Match,
    Suggest,
    Unknown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub provider_kind: String,
    pub model_id: Option<String>,
    pub adapter_id: Option<String>,
    pub operation_id: Option<String>,
    pub workflow_id: Option<String>,
    pub workflow_version: Option<String>,
    pub workflow_digest: Option<String>,
    pub mode: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub schema_version: u32,
    pub profile_id: String,
    pub skill_id: String,
    pub targets: Vec<TargetSelector>,
    pub modes: Vec<ModeRules>,
    pub fixtures: Vec<Fixture>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetSelector {
    pub canonical_target_id: String,
    pub provider_kind: Option<String>,
    #[serde(default)]
    pub model_ids: Vec<String>,
    pub adapter_id: Option<String>,
    pub operation_id: Option<String>,
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub workflow_versions: Vec<String>,
    /// The verified source hash identifies a workflow regardless of the local library entry ID.
    #[serde(default)]
    pub workflow_digests: Vec<String>,
    #[serde(default)]
    pub modes: Vec<String>,
    pub rule_mode: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModeRules {
    pub modes: Vec<String>,
    pub media_syntax: MediaSyntax,
    pub description_languages: DescriptionLanguages,
    pub time_notation: TimeNotation,
    #[serde(default)]
    pub sections: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaSyntax {
    H3,
    Qwen,
    None,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DescriptionLanguages {
    English,
    FollowInput,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeNotation {
    SecondsLabels,
    Unrestricted,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaCounts {
    pub images: usize,
    pub videos: usize,
    pub audio: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fixture {
    pub mode: String,
    pub prompt: String,
    pub media: MediaCounts,
    pub expected: FormatStatus,
    pub source: String,
}

impl Profile {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let profile: Self = serde_json::from_slice(bytes).ok()?;
        let mut modes = std::collections::BTreeSet::new();
        if profile.schema_version != 1
            || profile.profile_id.trim().is_empty()
            || profile.skill_id.trim().is_empty()
            || profile.targets.is_empty()
            || profile.targets.iter().any(|selector| !selector.valid())
            || profile.modes.is_empty()
            || profile.modes.iter().any(|rules| {
                rules.modes.is_empty()
                    || rules
                        .modes
                        .iter()
                        .any(|mode| mode.trim().is_empty() || !modes.insert(mode))
                    || rules
                        .sections
                        .iter()
                        .any(|section| section.trim().is_empty())
            })
            || profile.fixtures.is_empty()
            || profile.targets.iter().any(|target| {
                target
                    .rule_mode
                    .as_ref()
                    .is_some_and(|mode| !modes.contains(mode))
            })
            || profile
                .fixtures
                .iter()
                .any(|f| f.source.trim().is_empty() || !modes.contains(&f.mode))
        {
            return None;
        }
        Some(profile)
    }

    pub fn rules(&self, mode: &str) -> Option<&ModeRules> {
        self.modes
            .iter()
            .find(|rules| rules.modes.iter().any(|id| id == mode))
    }
}

impl TargetSelector {
    fn valid(&self) -> bool {
        !self.canonical_target_id.trim().is_empty()
            && (self.adapter_id.is_some() == self.operation_id.is_some())
            && (self.workflow_id.is_some() != self.workflow_versions.is_empty())
            && self.workflow_digests.iter().all(|digest| {
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
            && (self.adapter_id.is_some()
                || self.workflow_id.is_some()
                || !self.workflow_digests.is_empty()
                || (self.provider_kind.is_some() && !self.model_ids.is_empty()))
    }

    fn priority(&self, target: &Target) -> Option<u8> {
        if (!self.modes.is_empty() && !self.modes.contains(&target.mode))
            || self
                .provider_kind
                .as_ref()
                .is_some_and(|id| id != &target.provider_kind)
            || (!self.model_ids.is_empty()
                && !target
                    .model_id
                    .as_ref()
                    .is_some_and(|id| self.model_ids.contains(id)))
            || (self.adapter_id.is_some()
                && (self.adapter_id != target.adapter_id
                    || self.operation_id != target.operation_id))
            || (self.workflow_id.is_some()
                && (self.workflow_id != target.workflow_id
                    || !target
                        .workflow_version
                        .as_ref()
                        .is_some_and(|v| self.workflow_versions.contains(v))))
            || (!self.workflow_digests.is_empty()
                && !target
                    .workflow_digest
                    .as_ref()
                    .is_some_and(|digest| self.workflow_digests.contains(digest)))
        {
            return None;
        }
        Some(if self.adapter_id.is_some() {
            3
        } else if self.workflow_id.is_some() || !self.workflow_digests.is_empty() {
            2
        } else {
            1
        })
    }
}

pub fn resolve<'a>(
    profiles: impl IntoIterator<Item = &'a Profile>,
    target: &Target,
) -> Option<(&'a Profile, &'a TargetSelector, &'a ModeRules)> {
    let mut chosen = None;
    let mut best = 0;
    let mut tied = false;
    for profile in profiles {
        for selector in &profile.targets {
            let Some(priority) = selector.priority(target) else {
                continue;
            };
            let Some(rules) = profile.rules(selector.rule_mode.as_deref().unwrap_or(&target.mode))
            else {
                continue;
            };
            if priority > best {
                best = priority;
                chosen = Some((profile, selector, rules));
                tied = false;
            } else if priority == best
                && !chosen.is_some_and(|(p, s, _)| {
                    std::ptr::eq(p, profile)
                        && s.canonical_target_id == selector.canonical_target_id
                })
            {
                tied = true;
            }
        }
    }
    if tied {
        None
    } else {
        chosen
    }
}

fn description_only(text: &str) -> (String, bool) {
    let mut result = String::new();
    let mut closing_quote = None;
    for ch in text.chars() {
        if let Some(closing) = closing_quote {
            if ch == closing {
                closing_quote = None;
                result.push(' ');
            }
            continue;
        }
        closing_quote = match ch {
            '"' => Some('"'),
            '“' => Some('”'),
            '「' => Some('」'),
            '『' => Some('』'),
            _ => None,
        };
        if closing_quote.is_none() {
            result.push(ch);
        }
    }
    (result, closing_quote.is_none())
}

/// Well-formed H3 vocal slots become a single space. A recognized `<d>` / `</d>`
/// that does not pair is an error. Callers decide whether this grammar applies.
fn mask_vocal_slots(text: &str) -> Result<String, ()> {
    let mut out = String::new();
    let mut rest = text;
    loop {
        match (rest.find("<d>"), rest.find("</d>")) {
            (None, None) => {
                out.push_str(rest);
                return Ok(out);
            }
            (Some(open), Some(close)) if open < close => {
                out.push_str(&rest[..open]);
                out.push(' ');
                rest = &rest[close + "</d>".len()..];
            }
            _ => return Err(()),
        }
    }
}

fn section_header(line: &str, section: &str) -> bool {
    let line = line.trim();
    line == format!("<{section}>")
        || line
            .strip_prefix(section)
            .is_some_and(|rest| rest.starts_with(':'))
}

fn any_section_header(description: &str, sections: &[String]) -> bool {
    description
        .lines()
        .any(|line| sections.iter().any(|section| section_header(line, section)))
}

/// `(every required header is present in order, at least one header was found before a gap)`.
fn scan_sections(description: &str, sections: &[String]) -> (bool, bool) {
    let mut lines = description.lines();
    let mut any_found = false;
    for section in sections {
        if lines.any(|line| section_header(line, section)) {
            any_found = true;
        } else {
            return (false, any_found);
        }
    }
    (true, any_found)
}

fn alphabetic_len(text: &str) -> usize {
    text.chars().filter(|ch| ch.is_alphabetic()).count()
}

fn machine_timecode(description: &str) -> bool {
    description.match_indices('[').any(|(index, _)| {
        let item = description[index + 1..]
            .split(']')
            .next()
            .unwrap_or_default();
        let segments: Vec<&str> = item.split(':').collect();
        (2..=3).contains(&segments.len())
            && segments.iter().all(|segment| {
                !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
}

fn prose_letter_count(description: &str, sections: &[String]) -> usize {
    alphabetic_len(
        &description
            .lines()
            .filter(|line| {
                !sections
                    .iter()
                    .any(|section| line.trim() == format!("<{section}>"))
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn valid_references(text: &str, media: MediaCounts, syntax: MediaSyntax) -> bool {
    let forms = [
        ("@图", "", media.images, true),
        ("@视频", "", media.videos, true),
        ("@音频", "", media.audio, true),
        ("<Picture", ">", media.images, syntax == MediaSyntax::H3),
        ("<Video", ">", media.videos, syntax == MediaSyntax::H3),
        ("<Audio", ">", media.audio, syntax == MediaSyntax::H3),
        (
            "<image",
            ">",
            media.images,
            syntax == MediaSyntax::Qwen && media.images > 1,
        ),
    ];
    forms.into_iter().all(|(prefix, suffix, count, allowed)| {
        text.match_indices(prefix).all(|(index, _)| {
            let tail = &text[index + prefix.len()..];
            let tail = if syntax == MediaSyntax::H3 && prefix.starts_with('<') {
                tail.trim_start()
            } else {
                tail
            };
            let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return suffix.is_empty();
            }
            allowed
                && tail[digits..].starts_with(suffix)
                && tail[..digits]
                    .parse::<usize>()
                    .is_ok_and(|n| n > 0 && n <= count)
        })
    })
}

pub fn inspect(rules: &ModeRules, prompt: &str, media: MediaCounts) -> FormatStatus {
    let (description, paired) = description_only(prompt);
    if !valid_references(&description, media, rules.media_syntax) {
        return FormatStatus::Suggest;
    }
    let (sections_ok, _) = scan_sections(&description, &rules.sections);
    if !sections_ok {
        return if alphabetic_len(&description) >= 12 {
            FormatStatus::Suggest
        } else {
            FormatStatus::Unknown
        };
    }
    if matches!(rules.time_notation, TimeNotation::SecondsLabels) && machine_timecode(&description)
    {
        return FormatStatus::Suggest;
    }
    let prose_letters = prose_letter_count(&description, &rules.sections);
    if !paired || prose_letters < 12 {
        return FormatStatus::Unknown;
    }
    if matches!(rules.description_languages, DescriptionLanguages::English) {
        let prose: String = description
            .lines()
            .filter(|line| {
                !rules
                    .sections
                    .iter()
                    .any(|section| line.trim() == format!("<{section}>"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        if prose
            .chars()
            .filter(|ch| matches!(ch, '\u{3400}'..='\u{9fff}' | '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}'))
            .count()
            >= 4
        {
            return FormatStatus::Suggest;
        }
        if prose
            .split_whitespace()
            .filter(|word| word.bytes().filter(u8::is_ascii_alphabetic).count() >= 2)
            .take(4)
            .count()
            < 4
        {
            return FormatStatus::Unknown;
        }
    }
    FormatStatus::Match
}

pub const LANGUAGE_RESOURCE: &str = "references/submission-language.v1.json";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LanguagePolicy {
    schema_version: u32,
    profile_id: String,
    checks: Vec<LanguageCheck>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LanguageCheck {
    modes: Vec<String>,
    sections: Vec<String>,
    min_han: u32,
    min_han_percent: u32,
}

impl LanguagePolicy {
    pub fn parse(bytes: &[u8], profile: &Profile) -> Option<Self> {
        let policy: Self = serde_json::from_slice(bytes).ok()?;
        if policy.schema_version != 1 || policy.profile_id != profile.profile_id {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        for check in &policy.checks {
            if check.modes.is_empty()
                || check.sections.is_empty()
                || check.min_han == 0
                || !(1..=100).contains(&check.min_han_percent)
            {
                return None;
            }
            for mode in &check.modes {
                let rules = profile.rules(mode)?;
                if mode.trim().is_empty()
                    || !seen.insert(mode)
                    || !matches!(rules.description_languages, DescriptionLanguages::English)
                    || check.sections.iter().enumerate().any(|(i, s)| {
                        s.trim().is_empty()
                            || !rules.sections.contains(s)
                            || check.sections[..i].contains(s)
                    })
                {
                    return None;
                }
            }
        }
        Some(policy)
    }

    pub fn for_mode(&self, mode: &str) -> Option<&LanguageCheck> {
        self.checks
            .iter()
            .find(|check| check.modes.iter().any(|m| m == mode))
    }
}

// Consume only known labels with a numeric argument. Prose stays intact.
fn skip_label(text: &str) -> Option<&str> {
    for prefix in [
        "<Picture", "<Video", "<Audio", "<image", "@图", "@视频", "@音频", "Shot", "shot", "镜头",
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let start = rest.trim_start().trim_start_matches('#');
            let end = start.trim_start_matches(|ch: char| ch.is_ascii_digit());
            if start.len() != end.len() {
                if prefix.starts_with('<') {
                    return end.strip_prefix('>');
                }
                return Some(end);
            }
        }
    }
    None
}

impl LanguageCheck {
    fn measure(&self, description: &str, sections: &[String]) -> (u64, u64) {
        let mut active = false;
        let (mut han, mut letters) = (0, 0);
        for line in description.lines() {
            let mut text = line.trim();
            if let Some(section) = sections.iter().find(|s| section_header(text, s)) {
                active = self.sections.contains(section);
                text = text.split_once(':').map_or("", |(_, body)| body);
            } else if sections.iter().any(|s| text == format!("</{s}>")) {
                active = false;
            }
            if !active {
                continue;
            }
            let mut previous_digit = false;
            while let Some(ch) = text.chars().next() {
                if let Some(rest) = skip_label(text) {
                    text = rest;
                    previous_digit = false;
                    continue;
                }
                if previous_digit
                    && matches!(ch, 's' | 'S' | '秒')
                    && !text[ch.len_utf8()..].starts_with(|c: char| c.is_ascii_alphabetic())
                {
                    text = &text[ch.len_utf8()..];
                    previous_digit = false;
                    continue;
                }
                if !ch.is_whitespace() {
                    previous_digit = ch.is_ascii_digit();
                }
                han += u64::from(matches!(ch,'\u{3400}'..='\u{4dbf}'|'\u{4e00}'..='\u{9fff}'));
                letters += u64::from(ch.is_alphabetic());
                text = &text[ch.len_utf8()..];
            }
        }
        (han, letters)
    }
}

/// Only an explicitly enabled video policy adds a language suggestion.
pub fn submission_status(
    rules: &ModeRules,
    prompt: &str,
    media: MediaCounts,
    video: bool,
    policy: Option<&LanguageCheck>,
) -> FormatStatus {
    submission_details(rules, prompt, media, video, policy).0
}

pub fn submission_details(
    rules: &ModeRules,
    prompt: &str,
    media: MediaCounts,
    video: bool,
    policy: Option<&LanguageCheck>,
) -> (FormatStatus, Option<(u64, u64)>) {
    let mut counts = None;
    let status = (|| {
        let (quoted, paired) = description_only(prompt);
        let description = if video {
            match mask_vocal_slots(&quoted) {
                Ok(masked) => masked,
                Err(()) => return FormatStatus::Suggest,
            }
        } else {
            quoted
        };
        if !valid_references(&description, media, rules.media_syntax) {
            return FormatStatus::Suggest;
        }
        let (sections_ok, _) = scan_sections(&description, &rules.sections);
        let determined =
            any_section_header(&description, &rules.sections) || alphabetic_len(&description) >= 12;
        if !sections_ok && determined {
            return FormatStatus::Suggest;
        }
        if !sections_ok {
            return FormatStatus::Unknown;
        }
        if matches!(rules.time_notation, TimeNotation::SecondsLabels)
            && machine_timecode(&description)
        {
            return FormatStatus::Suggest;
        }
        if !paired || prose_letter_count(&description, &rules.sections) < 12 {
            return FormatStatus::Unknown;
        }
        if let Some(check) = policy.filter(|_| video) {
            let (han, letters) = check.measure(&description, &rules.sections);
            counts = Some((han, letters));
            if letters > 0
                && han >= u64::from(check.min_han)
                && 100 * han >= u64::from(check.min_han_percent) * letters
            {
                return FormatStatus::Suggest;
            }
        }
        FormatStatus::Match
    })();
    (status, counts)
}
