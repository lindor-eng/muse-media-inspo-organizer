//! Colours asked for in words, against the colours pictures really have: captions only mention a
//! colour when the model happened to notice it.

use std::sync::LazyLock;

use regex::Regex;

use crate::palette::PaletteColor;

pub type Rgb = [f64; 3];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorIntent {
    pub targets: Vec<(String, Rgb)>,
    pub monochrome: bool,
}

const WORDS: [(&[&str], Rgb); 14] = [
    (&["red", "crimson", "scarlet"], [220.0, 40.0, 40.0]),
    (
        &["orange", "tangerine", "amber", "terracotta"],
        [240.0, 130.0, 40.0],
    ),
    (
        &["yellow", "golden", "gold", "mustard"],
        [235.0, 200.0, 50.0],
    ),
    (
        &["green", "emerald", "olive", "sage", "mint"],
        [70.0, 160.0, 80.0],
    ),
    (&["teal", "turquoise", "aqua", "cyan"], [50.0, 180.0, 180.0]),
    (
        &["blue", "navy", "cobalt", "azure", "indigo"],
        [50.0, 100.0, 210.0],
    ),
    (
        &["purple", "violet", "lavender", "lilac"],
        [140.0, 80.0, 200.0],
    ),
    (
        &["pink", "rose", "magenta", "fuchsia", "blush"],
        [230.0, 100.0, 170.0],
    ),
    (
        &["brown", "tan", "beige", "sepia", "earthy"],
        [150.0, 105.0, 70.0],
    ),
    (&["black"], [25.0, 25.0, 25.0]),
    (&["white", "cream", "ivory"], [240.0, 238.0, 232.0]),
    (&["gray", "grey", "silver"], [128.0, 128.0, 128.0]),
    (&["warm"], [230.0, 140.0, 60.0]),
    (&["cool"], [80.0, 120.0, 200.0]),
];

static MONOCHROME: LazyLock<Regex> = LazyLock::new(|| {
    let words = r"black[\s-]?and[\s-]?white|b&w|monochromes?|monochromatic|gr[ae]yscale";
    Regex::new(&format!(r"(?i)(?-u:\b)(?:{words})(?-u:\b)")).expect("a pattern")
});
static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let pattern = |words: &[&str]| format!(r"(?i)(?-u:\b)(?:{})(?:s|es)?(?-u:\b)", words.join("|"));
    WORDS
        .iter()
        .map(|(words, _)| Regex::new(&pattern(words)).expect("a pattern"))
        .collect()
});

impl ColorIntent {
    pub fn in_words(prompt: &str) -> Self {
        // "Black and white" isn't asking for black, or for white.
        let rest = MONOCHROME.replace_all(prompt, " ");
        let targets = WORDS
            .iter()
            .zip(PATTERNS.iter())
            .filter(|(_, pattern)| pattern.is_match(&rest))
            .map(|((words, rgb), _)| (words[0].to_owned(), *rgb))
            .collect();
        Self {
            targets,
            monochrome: MONOCHROME.is_match(prompt),
        }
    }

    /// From colours the model picked out, which can be any it has a word for.
    pub fn from_named(colors: &[(String, String)], monochrome: bool) -> Self {
        let targets = colors
            .iter()
            .filter_map(|(name, hex)| Some((name.clone(), rgb(hex)?)))
            .collect();
        Self {
            targets,
            monochrome,
        }
    }

    /// How well a palette matches, 0 to 1. Nothing if no colour was asked for, or there's no palette.
    pub fn score(&self, palette: &[PaletteColor]) -> Option<f64> {
        if palette.is_empty() {
            return None;
        }
        if self.monochrome {
            let colorfulness = colorfulness(palette)?;
            return Some(1.0 - ((colorfulness - 0.08) / 0.22).clamp(0.0, 1.0));
        }
        if self.targets.is_empty() {
            return None;
        }
        let sum = self
            .targets
            .iter()
            .fold(0.0, |sum, (_, rgb)| sum + coverage(*rgb, palette));
        Some(sum / self.targets.len() as f64)
    }
}

pub fn rgb(hex: &str) -> Option<Rgb> {
    let hex = hex.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([16, 8, 0].map(|shift| f64::from(n >> shift & 0xff)))
}

/// 1 for the same colour, 0 for black against white.
pub fn closeness(a: Rgb, b: Rgb) -> f64 {
    let [r, g, b] = [0, 1, 2].map(|c| (a[c] - b[c]) / 255.0);
    1.0 - ((r * r + g * g + b * b).sqrt() / 3f64.sqrt()).min(1.0)
}

/// How much of a palette is close to a colour. Anything not fairly close counts for nothing, or
/// navy would half match orange.
fn coverage(target: Rgb, palette: &[PaletteColor]) -> f64 {
    let (mut covered, mut total) = (0.0, 0.0);
    for color in palette {
        let Some(rgb) = rgb(&color.hex) else { continue };
        covered += ((closeness(target, rgb) - 0.55) / 0.45).max(0.0) * color.percentage;
        total += color.percentage;
    }
    if total <= 0.0 {
        0.0
    } else {
        (covered / total).min(1.0)
    }
}

pub(super) fn colorfulness(palette: &[PaletteColor]) -> Option<f64> {
    let (mut sum, mut total) = (0.0, 0.0);
    for color in palette {
        let Some([r, g, b]) = rgb(&color.hex) else {
            continue;
        };
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        sum += if max == 0.0 { 0.0 } else { (max - min) / max } * color.percentage;
        total += color.percentage;
    }
    (total > 0.0).then_some(sum / total)
}
