//! Shortens what a release says about itself to what fits in the update dialog: a warning if there
//! is one, and a line for each point.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

/// About a line in the dialog.
const LONGEST: usize = 72;
/// The one thing worth reading in full gets more room.
const LONGEST_WARNING: usize = 110;
const MOST: usize = 5;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Highlights {
    /// Something to do by hand, or that no longer works as it did.
    pub warning: Option<String>,
    pub items: Vec<String>,
    /// How many points there were no room for.
    pub more: usize,
}

macro_rules! pattern {
    ($pattern:literal) => {{
        static PATTERN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("a pattern"));
        &*PATTERN
    }};
}

/// Takes `mark` from around words it emphasises, but not from inside `snake_case` or `2*3`.
fn unmark(text: &str, mark: char) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == mark;
    let mut plain = String::with_capacity(text.len());
    let mut before = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if c == mark
            && !before.is_some_and(word)
            && let Some(end) = after.find(mark).filter(|end| *end > 0)
            && let left = &after[end + mark.len_utf8()..]
            && !left.starts_with(|next: char| next == '_' || next.is_ascii_alphanumeric())
        {
            plain.push_str(&after[..end]);
            (before, rest) = (Some(mark), left);
            continue;
        }
        plain.push(c);
        (before, rest) = (Some(c), after);
    }
    plain
}

/// Without Markdown inside the line.
fn plain(text: &str) -> String {
    let text = pattern!(r"!\[[^\]]*\]\([^)]*\)").replace_all(text, "");
    let text = pattern!(r"\[([^\]]+)\]\([^)]*\)").replace_all(&text, "$1");
    let text = pattern!(r"`([^`]+)`").replace_all(&text, "$1");
    let text = pattern!(r"\*\*([^*]+)\*\*").replace_all(&text, "$1");
    let text = unmark(&unmark(&text, '*'), '_');
    pattern!(r"\s+").replace_all(&text, " ").trim().into()
}

fn without_lead_marks(text: &str) -> String {
    pattern!(r"^[\s\p{Extended_Pictographic}\x{fe0f}:—–-]+")
        .replace(text, "")
        .trim()
        .into()
}

fn shorten(text: String, longest: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= longest {
        return text;
    }
    let mut cut = &units[..longest];
    let space = cut.iter().rposition(|unit| *unit == u16::from(b' '));
    if let Some(space) = space.filter(|space| *space as f64 > longest as f64 * 0.6) {
        cut = &cut[..space];
    }
    let kept: String = char::decode_utf16(cut.iter().copied())
        .map_while(Result::ok)
        .collect();
    format!("{}…", pattern!(r"[\s,;:.—–-]+$").replace(&kept, ""))
}

fn first_sentence(text: &str) -> &str {
    pattern!(r"^(.+?[.!?])(?:\s|$)")
        .captures(text)
        .map_or(text, |found| found.get(1).map_or(text, |m| m.as_str()))
}

/// What's in bold at the start is the author's own summary; otherwise it's the first sentence.
fn headline(text: &str) -> String {
    let bold = pattern!(r"^\s*\*\*(.+?)\*\*").captures(text);
    let short = match &bold {
        Some(bold) => plain(&bold[1]),
        None => plain(first_sentence(text)),
    };
    let short = without_lead_marks(&short);
    let short = pattern!(r"\s*\.$").replace(&short, "");
    // An aside at the end is the first thing to go.
    pattern!(r"\s*\([^()]*\)$").replace(&short, "").into()
}

/// Each bullet is a point of its own, and so is a paragraph.
fn points(block: &str) -> Vec<String> {
    let bullet = pattern!(r"^\s*[-*]\s+");
    let lines: Vec<&str> = block.split('\n').collect();
    if !lines.iter().any(|line| bullet.is_match(line)) {
        return vec![block.into()];
    }
    lines
        .iter()
        .map(|line| bullet.replace(line, "").into_owned())
        .collect()
}

pub fn summarize(notes: &str) -> Highlights {
    // About getting it, not what's in it.
    let about_getting_it = pattern!(
        r"(?i)^(install(?-u:\b)|to install(?-u:\b)|download(?-u:\b)|requires(?-u:\b)|full changelog(?-u:\b)|sha-?256|checksum|built from(?-u:\b))"
    );
    let warns = pattern!(
        r"(?i)^(warning|important|heads?[- ]up|read this|breaking|action required)(?-u:\b)"
    );
    let mut warning = None;
    let mut found: Vec<(String, bool)> = vec![];
    let notes = notes.replace("\r\n", "\n");
    let blocks = pattern!(r"\n{2,}").split(&notes);
    for point in blocks.flat_map(points) {
        let point = point.trim();
        if point.is_empty() || pattern!(r"^-{3,}$").is_match(point) {
            continue;
        }
        let heading = pattern!(r"^#{1,6}\s+(.*)$").captures(point);
        let body = heading
            .as_ref()
            .map_or(point, |h| h.get(1).map_or("", |m| m.as_str()));
        let text = plain(body);
        if text.is_empty() || about_getting_it.is_match(&text) {
            continue;
        }
        if text.contains(['⚠', '❗', '‼', '🚨']) || warns.is_match(&without_lead_marks(&text))
        {
            warning.get_or_insert_with(|| {
                let first = without_lead_marks(&plain(first_sentence(body)));
                shorten(first, LONGEST_WARNING)
            });
            continue;
        }
        // "What's fixed" says nothing by itself.
        if heading.is_some() {
            continue;
        }
        let text = shorten(headline(body), LONGEST);
        if !text.is_empty() {
            found.push((text, body.trim_start().starts_with("**")));
        }
    }
    // Once some points are in bold, the paragraphs that aren't only go into detail.
    if found.iter().filter(|(_, bold)| *bold).count() >= 2 {
        found.retain(|(_, bold)| *bold);
    }
    let mut seen = HashSet::new();
    let mut items: Vec<String> = found.into_iter().map(|(text, _)| text).collect();
    items.retain(|text| seen.insert(text.to_lowercase()));
    let more = items.len().saturating_sub(MOST);
    items.truncate(MOST);
    Highlights {
        warning,
        items,
        more,
    }
}
