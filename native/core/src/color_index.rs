//! Whether a picture is colourful, and its one or two leading hues, read off its thumbnail.

use crate::pictures::{Fit, Resize, Source, Steps, pixels};

/// 30° each, from red.
pub const HUE_BINS: usize = 12;

const MIN_LUMA: u8 = 18;
const VIVID: u8 = 32;
const HAS_HUE: u8 = 14;
const COLOURFUL_SHARE: f64 = 0.032;
/// A hue leads if at least this share of the picture has it.
const LEADING_SHARE: f64 = 0.165;
/// A second hue has to be this many bins away,
const SECOND_STEPS: usize = 3;
/// this large beside the first,
const SECOND_TO_FIRST: f64 = 0.18;
/// and this share of the picture.
const SECOND_SHARE: f64 = 0.038;

/// The `indexed_*` columns of `images`.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct ColorIndex {
    pub chromatic: bool,
    pub hue_bucket: Option<usize>,
    pub hue_strength: Option<f64>,
    pub hue_degrees: Option<f64>,
    pub hue_bucket_2: Option<usize>,
    pub hue_strength_2: Option<f64>,
}

/// Steps between two bins the short way round.
pub fn ring_steps(a: usize, b: usize) -> usize {
    a.abs_diff(b).min(HUE_BINS - a.abs_diff(b))
}

/// The leading hues of a picture, as `(bin, share of the picture)`.
#[derive(Clone, Copy, Default, Debug)]
pub struct Hues {
    pub first: Option<(usize, f64)>,
    pub second: Option<(usize, f64)>,
}

/// How strong the first of a pair of hues has to be.
const PAIR_FIRST: f64 = 0.17;

impl Hues {
    /// Both hues, if there are clearly two.
    fn pair(&self, second_share: f64) -> Option<(usize, usize)> {
        let ((a, first), (b, second)) = (self.first?, self.second?);
        let clear = first >= PAIR_FIRST && second >= second_share;
        (clear && ring_steps(a, b) >= SECOND_STEPS).then_some((a, b))
    }

    /// What to multiply a likeness of palettes by for how well the hues agree.
    pub fn agreement(&self, other: &Self) -> f64 {
        const SURE: f64 = 0.3;
        if self.pair(0.036).is_some() && other.pair(0.036).is_some() {
            let (Some((a, b)), Some((c, d))) = (self.pair(SECOND_SHARE), other.pair(SECOND_SHARE))
            else {
                return 1.0;
            };
            let apart =
                (ring_steps(a, c) + ring_steps(b, d)).min(ring_steps(a, d) + ring_steps(b, c));
            return 1.0 + 0.158 * (1.0 - (apart as f64 / 16.0).min(1.0)).max(0.0);
        }
        match (self.first, other.first) {
            (Some((a, x)), Some((b, y))) if x >= SURE && y >= SURE => {
                let apart = ring_steps(a, b) as f64 / (HUE_BINS as f64 / 2.0);
                0.72 + 0.28 * (1.0 - apart)
            }
            _ => 1.0,
        }
    }
}

fn hue(r: u8, g: u8, b: u8) -> Option<f64> {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 4 {
        return None;
    }
    let (r, g, b, d) = (
        f64::from(r),
        f64::from(g),
        f64::from(b),
        f64::from(max - min),
    );
    let max = f64::from(max);
    let hue = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    Some(hue.rem_euclid(360.0))
}

/// The first of the largest.
fn largest(bins: &[u32; HUE_BINS]) -> usize {
    (0..HUE_BINS).rev().max_by_key(|&i| bins[i]).unwrap_or(0)
}

/// `None` if the picture can't be read or is all but black.
pub fn compute(source: Source) -> Option<ColorIndex> {
    let resize = Resize {
        width: 112,
        height: 112,
        fit: Fit::Inside,
        only_shrink: false,
    };
    let steps = Steps {
        resize: Some(resize),
        on_white: true,
        grey: false,
        wide: false,
    };
    let image = pixels(source, steps).ok()?;
    if image.channels < 3 {
        return None;
    }

    let (mut vivid, mut weight, mut lit) = (0.0, 0.0, 0u32);
    let mut bins = [0u32; HUE_BINS];
    let mut direction = [(0.0f64, 0.0f64); HUE_BINS];
    for pixel in image.data.chunks_exact(image.channels) {
        let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
        let max = r.max(g).max(b);
        if max < MIN_LUMA {
            continue;
        }
        let spread = max - r.min(g).min(b);
        let light = f64::from(max) / 255.0;
        weight += light;
        lit += 1;
        if spread >= VIVID {
            vivid += light;
        }
        if spread >= HAS_HUE
            && let Some(hue) = hue(r, g, b)
        {
            let bin = (hue / 30.0) as usize % HUE_BINS;
            bins[bin] += 1;
            let angle = hue * std::f64::consts::PI / 180.0;
            // Each system's own sine rounds its own way, and libraries sync between them.
            direction[bin].0 += libm::sin(angle);
            direction[bin].1 += libm::cos(angle);
        }
    }
    if weight <= 1e-6 {
        return None;
    }
    if vivid / weight < COLOURFUL_SHARE {
        return Some(ColorIndex::default());
    }

    let share = |bin: usize| f64::from(bins[bin]) / f64::from(lit);
    let first = largest(&bins);
    let mut index = ColorIndex {
        chromatic: true,
        hue_strength: Some(share(first)).filter(|s| *s > 0.0),
        ..Default::default()
    };
    if share(first) < LEADING_SHARE {
        return Some(index);
    }
    index.hue_bucket = Some(first);
    let (sin, cos) = direction[first];
    if sin.abs() > 1e-6 || cos.abs() > 1e-6 {
        index.hue_degrees =
            Some((libm::atan2(sin, cos) * 180.0 / std::f64::consts::PI).rem_euclid(360.0));
    }

    let mut rest = bins;
    rest[first] = 0;
    let second = largest(&rest);
    if share(second) >= SECOND_SHARE
        && f64::from(bins[second]) / f64::from(bins[first]) >= SECOND_TO_FIRST
        && ring_steps(first, second) >= SECOND_STEPS
    {
        index.hue_bucket_2 = Some(second);
        index.hue_strength_2 = Some(share(second));
    }
    Some(index)
}
