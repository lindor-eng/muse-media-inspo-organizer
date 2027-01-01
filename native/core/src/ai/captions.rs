//! Making sense of the model's replies, which only mostly keep to the format they're asked for.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Description {
    /// For someone who can't see it.
    pub alt_text: String,
    /// For searching by.
    pub notes: String,
    pub tags: Vec<String>,
}

macro_rules! pattern {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).expect("a pattern"));
    };
}
// `Alt:`, `**Alt:**`, `Alt text:` and `Alt-text:`, each to the end of its line.
pattern!(
    ALT,
    r"(?im)^\s*\**\s*alt(?:[\s-]?text)?\s*:\**\s*([^\r\n\u2028\u2029]+)"
);
pattern!(
    NOTES,
    r"(?im)^\s*\**\s*description\s*:\**\s*([^\r\n\u2028\u2029]+)"
);
pattern!(
    TAGS,
    r"(?im)^\s*\**\s*tags?\s*:\**\s*([^\r\n\u2028\u2029]+)"
);
pattern!(TAGS_WITHIN, r"(?is)\A(.*?)[\s.]*(?-u:\b)tags\s*:\s*(.+)\z");
pattern!(TAGS_LINE, r"(?im)^\s*\**\s*tags?\s*:");
pattern!(SENTENCE_END, r"[.!?]\s");
pattern!(LIST_MARK, r"^\s*(?:[0-9]+[.)]\s*|[-*•]\s*)");

/// Length as JavaScript counts it.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn first(text: &str, limit: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, c)| {
        used += c.len_utf16();
        used > limit
    });
    &text[..end.map_or(text.len(), |(i, _)| i)]
}

/// Without the bold, brackets and quotes models like to put round things.
fn clean(field: &str) -> &str {
    let field = field.trim_start_matches('*').trim_start();
    let field = field.trim_end().trim_end_matches('*');
    let field = field.strip_prefix('[').unwrap_or(field);
    let field = field.strip_suffix(']').unwrap_or(field);
    let field = field.strip_prefix(['"', '\'']).unwrap_or(field);
    field.strip_suffix(['"', '\'']).unwrap_or(field).trim()
}

fn tag_list(field: &str) -> Vec<String> {
    clean(field)
        .split([',', ';'])
        .map(|tag| {
            let tag = tag.trim().to_lowercase();
            tag.strip_prefix(['#', '*', '-'])
                .map(|t| t.trim_start().to_owned())
                .unwrap_or(tag)
        })
        .filter(|tag| (2..30).contains(&length(tag)))
        .take(14)
        .collect()
}

pub fn description(reply: &str) -> Description {
    let field =
        |pattern: &Regex| -> Option<String> { Some(pattern.captures(reply)?[1].to_owned()) };
    let mut alt_text = field(&ALT)
        .map(|f| clean(&f).to_owned())
        .unwrap_or_default();
    let mut notes = field(&NOTES)
        .map(|f| clean(&f).to_owned())
        .unwrap_or_default();
    let tags_field = field(&TAGS);
    let mut tags = tags_field.as_deref().map(tag_list).unwrap_or_default();

    // Sometimes the tags run on from the end of the description.
    if tags.is_empty()
        && let Some(split) = TAGS_WITHIN.captures(&notes)
    {
        tags = tag_list(&split[2]);
        notes = split[1].trim().to_owned();
    }
    // Sometimes there's just prose, perhaps with tags after it.
    if notes.is_empty() && alt_text.is_empty() {
        let end = tags_field
            .and_then(|_| TAGS_LINE.find(reply))
            .map_or(reply.len(), |m| m.start());
        notes = reply[..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    }
    if alt_text.is_empty() {
        let sentence = SENTENCE_END
            .find(&notes)
            .map_or(notes.as_str(), |m| &notes[..=m.start()]);
        alt_text = first(sentence, 200).trim().to_owned();
    }
    Description {
        alt_text,
        notes,
        tags,
    }
}

/// Up to `count` lines of a list, without their numbers, leaving out any too short or long to be
/// a caption.
pub fn list(reply: &str, count: usize) -> Vec<String> {
    reply
        .split('\n')
        .map(|line| LIST_MARK.replace(line, "").trim().to_owned())
        .filter(|line| (20..=400).contains(&length(line)))
        .take(count)
        .collect()
}
