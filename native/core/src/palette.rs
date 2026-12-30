//! Up to six colours that sum a picture up. A port of `node-vibrant` 4.0.4 as Muse 1.6.0 uses it,
//! kept step for step, oddities included, so palettes match those already in people's libraries.

use std::path::Path;

use rusqlite::Connection;

use crate::color_index;
use crate::db::images;
use crate::pictures::{Source, Steps, pixels};

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteColor {
    /// `#rrggbb`
    pub hex: String,
    /// 0 to 1, of the palette.
    pub percentage: f64,
}

/// Most common first. Empty if the picture can't be read or is all white.
pub fn extract(source: Source) -> Vec<PaletteColor> {
    let Ok(image) = pixels(source, Steps::default()) else {
        return Vec::new();
    };
    let mut rgba = Vec::with_capacity(image.width * image.height * 4);
    for p in image.data.chunks_exact(image.channels) {
        rgba.extend_from_slice(&[p[0], p[1], p[2], p.get(3).copied().unwrap_or(255)]);
    }
    let mut small = shrink(&rgba, image.width, image.height);
    for p in small.as_chunks_mut::<4>().0 {
        if p[3] < 125 || (p[0] > 250 && p[1] > 250 && p[2] > 250) {
            p[3] = 0;
        }
    }

    let chosen = choose(&quantize(&small));
    let total: f64 = chosen.iter().map(|s| s.population).sum();
    let mut colors: Vec<_> = chosen
        .iter()
        .map(|s| PaletteColor {
            hex: s.hex(),
            percentage: if total > 0.0 {
                s.population / total
            } else {
                0.0
            },
        })
        .collect();
    colors.sort_by(|a, b| b.percentage.total_cmp(&a.percentage));
    colors
}

/// Works out a picture's palette and leading hues from its thumbnail, and keeps them with it.
pub fn store(db: &Connection, id: &str, thumbnail: &Path) -> rusqlite::Result<()> {
    let picture = Source::File(thumbnail);
    images::set_colors(db, id, &extract(picture))?;
    if let Some(index) = color_index::compute(picture) {
        images::set_color_index(db, id, &index)?;
    }
    Ok(())
}

// MARK: - Shrinking to a fifth (Jimp's resizer)

/// One way of the two-pass resize: `lines` runs of `len` pixels, `step` apart, become `target` long.
/// Sums are kept as `f32`, as the original keeps them, since that decides how some pixels round.
fn shrink_axis(
    from: &[f32],
    len: usize,
    lines: usize,
    target: usize,
    at: impl Fn(usize, usize) -> usize,
    to: impl Fn(usize, usize) -> usize,
    round: bool,
) -> Vec<f32> {
    let mut out = vec![0f32; target * lines * 4];
    let ratio = len as f64 / target as f64;
    let (end, mut actual, mut current) = (len * 4, 0usize, 0f64);
    let mut sums = vec![0f32; lines * 4];
    let mut opaque = vec![0f64; lines];
    for position in 0..target {
        sums.fill(0.0);
        opaque.fill(0.0);
        let mut weight = ratio;
        loop {
            let to_next = 1.0 + actual as f64 - current;
            let by = weight.min(to_next);
            for line in 0..lines {
                let pixel = &from[at(actual / 4, line)..][..4];
                let alpha = f64::from(pixel[3]);
                let sum = &mut sums[line * 4..][..4];
                if alpha != 0.0 {
                    for c in 0..3 {
                        sum[c] = (f64::from(sum[c]) + f64::from(pixel[c]) * by) as f32;
                    }
                    opaque[line] += by;
                }
                sum[3] = (f64::from(sum[3]) + alpha * by) as f32;
            }
            if weight >= to_next {
                actual += 4;
                current = actual as f64;
                weight -= to_next;
            } else {
                current += weight;
                break;
            }
            if !(weight > 0.0 && actual < end) {
                break;
            }
        }
        for line in 0..lines {
            let by = if opaque[line] != 0.0 {
                1.0 / opaque[line]
            } else {
                0.0
            };
            for c in 0..4 {
                let by = if c == 3 { 1.0 / ratio } else { by };
                let value = f64::from(sums[line * 4 + c]) * by;
                out[to(position, line) + c] = if round {
                    (value + 0.5).floor() as f32
                } else {
                    value as f32
                };
            }
        }
    }
    out
}

fn shrink(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let fifth = |side: usize| ((side as f64 * 0.2 + 0.5).floor() as usize).max(1);
    let (w, h) = (fifth(width), fifth(height));
    let mut image: Vec<f32> = rgba.iter().map(|&v| f32::from(v)).collect();
    if w != width {
        let (at, to) = (|x, y| (y * width + x) * 4, |x, y| (y * w + x) * 4);
        image = shrink_axis(&image, width, height, w, at, to, false);
    }
    if h != height {
        let at = |y, x| (y * w + x) * 4;
        image = shrink_axis(&image, height, w, h, at, at, true);
    }
    image.iter().map(|&v| v as u8).collect()
}

// MARK: - Grouping similar colours (modified median cut)

const COLORS: usize = 64;

struct Swatch {
    rgb: [f64; 3],
    population: f64,
}

struct Histogram(Vec<u32>);

impl Histogram {
    fn at(&self, [r, g, b]: [usize; 3]) -> u32 {
        self.0[(r << 10) + (g << 5) + b]
    }
}

/// A block of colours: the lowest and highest of red, green and blue, five bits each.
#[derive(Clone)]
struct Block {
    low: [usize; 3],
    high: [usize; 3],
    count: u32,
}

impl Block {
    fn new(low: [usize; 3], high: [usize; 3], histogram: &Histogram) -> Self {
        let mut block = Self {
            low,
            high,
            count: 0,
        };
        block.count = block.colors().map(|c| histogram.at(c)).sum();
        block
    }

    fn colors(&self) -> impl Iterator<Item = [usize; 3]> + use<> {
        let (l, h) = (self.low, self.high);
        (l[0]..=h[0]).flat_map(move |r| {
            (l[1]..=h[1]).flat_map(move |g| (l[2]..=h[2]).map(move |b| [r, g, b]))
        })
    }

    fn volume(&self) -> f64 {
        (0..3)
            .map(|c| (self.high[c] + 1).saturating_sub(self.low[c]) as f64)
            .product()
    }

    fn split(&self, histogram: &Histogram) -> Vec<Block> {
        if self.count == 1 {
            return vec![self.clone()];
        }
        let sides: [usize; 3] = std::array::from_fn(|c| self.high[c] - self.low[c] + 1);
        let longest = sides[0].max(sides[1]).max(sides[2]);
        let axis = sides.iter().position(|&s| s == longest).unwrap_or(0);
        let (low, high) = (self.low[axis], self.high[axis]);

        let mut below = vec![0u32; high + 1];
        for color in self.colors() {
            below[color[axis]] += histogram.at(color);
        }
        for i in low + 1..=high {
            below[i] += below[i - 1];
        }
        let total = below[high];
        let middle = below
            .iter()
            .position(|&n| f64::from(n) > f64::from(total) / 2.0)
            .unwrap_or(high);
        let above = |i: usize| if below[i] == 0 { 0 } else { total - below[i] };

        let (left, right) = (middle as f64 - low as f64, high as f64 - middle as f64);
        let mut cut = if left <= right {
            (high as f64 - 1.0)
                .min((middle as f64 + right / 2.0).trunc())
                .max(0.0)
        } else {
            (low as f64)
                .max((middle as f64 - 1.0 - left / 2.0).trunc())
                .min(high as f64)
        } as usize;
        while below[cut] == 0 {
            cut += 1;
        }
        let mut rest = above(cut);
        while rest == 0 && cut > 0 && below[cut - 1] != 0 {
            cut -= 1;
            rest = above(cut);
        }

        let (mut first_high, mut second_low) = (self.high, self.low);
        first_high[axis] = cut;
        second_low[axis] = cut + 1;
        vec![
            Block::new(self.low, first_high, histogram),
            Block::new(second_low, self.high, histogram),
        ]
    }

    fn average(&self, histogram: &Histogram) -> [f64; 3] {
        let mut sums = [0.0; 3];
        for color in self.colors() {
            let n = f64::from(histogram.at(color));
            for c in 0..3 {
                sums[c] += n * (color[c] as f64 + 0.5) * 8.0;
            }
        }
        sums.map(|sum| (sum / f64::from(self.count)).trunc())
    }
}

/// Splits the block that comes last by `rank` until there are `target`.
fn split_until(
    blocks: &mut Vec<Block>,
    target: usize,
    histogram: &Histogram,
    rank: fn(&Block) -> f64,
) {
    let mut before = blocks.len();
    while blocks.len() < target {
        blocks.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        let Some(block) = blocks.pop().filter(|b| b.count > 0) else {
            break;
        };
        let halves = block.split(histogram);
        blocks.extend(
            halves
                .into_iter()
                .enumerate()
                .filter(|(i, b)| *i == 0 || b.count > 0)
                .map(|(_, b)| b),
        );
        if blocks.len() == before {
            break;
        }
        before = blocks.len();
    }
}

fn quantize(rgba: &[u8]) -> Vec<Swatch> {
    let mut histogram = Histogram(vec![0; 1 << 15]);
    let (mut low, mut high) = ([usize::MAX; 3], [0; 3]);
    for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] != 0) {
        let color: [usize; 3] = std::array::from_fn(|c| usize::from(p[c] >> 3));
        histogram.0[(color[0] << 10) + (color[1] << 5) + color[2]] += 1;
        for c in 0..3 {
            low[c] = low[c].min(color[c]);
            high[c] = high[c].max(color[c]);
        }
    }
    if low[0] == usize::MAX {
        return Vec::new();
    }

    let by_volume: fn(&Block) -> f64 = |b| f64::from(b.count) * b.volume();
    let mut blocks = vec![Block::new(low, high, &histogram)];
    split_until(&mut blocks, COLORS * 3 / 4, &histogram, |b| {
        f64::from(b.count)
    });
    let left = COLORS.saturating_sub(blocks.len());
    split_until(&mut blocks, left, &histogram, by_volume);
    blocks.sort_by(|a, b| by_volume(a).total_cmp(&by_volume(b)));
    let swatch = |b: &Block| Swatch {
        rgb: b.average(&histogram),
        population: f64::from(b.count),
    };
    blocks
        .iter()
        .rev()
        .filter(|b| b.count > 0)
        .map(swatch)
        .collect()
}

// MARK: - Choosing the six

impl Swatch {
    fn hex(&self) -> String {
        // Red and green are cut to whole numbers, but blue is added as it is, and the size of the
        // sum rounds 186.99999999999997 up to 187.
        let [r, g, _] = self.rgb.map(|v| v as u32);
        let sum = f64::from((1 << 24) + (r << 16) + (g << 8)) + self.rgb[2];
        format!("#{:06x}", sum as u32 & 0xff_ffff)
    }

    fn hsl(&self) -> [f64; 3] {
        let [r, g, b] = self.rgb.map(|v| v / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let l = (max + min) / 2.0;
        if max == min {
            return [0.0, 0.0, l];
        }
        let d = max - min;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        [h / 6.0, s, l]
    }

    /// The same colour at another lightness, which no pixel has to have.
    fn at_lightness(&self, l: f64) -> Swatch {
        let [h, s, _] = self.hsl();
        let channel = |p: f64, q: f64, mut t: f64| {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 1.0 / 2.0 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        let rgb = if s == 0.0 {
            [l; 3]
        } else {
            let q = if l < 0.5 {
                l * (1.0 + s)
            } else {
                l + s - l * s
            };
            let p = 2.0 * l - q;
            [
                channel(p, q, h + 1.0 / 3.0),
                channel(p, q, h),
                channel(p, q, h - 1.0 / 3.0),
            ]
        };
        Swatch {
            rgb: rgb.map(|v| v * 255.0),
            population: 0.0,
        }
    }
}

struct Wanted {
    light: (f64, f64, f64),
    /// Lowest, target, highest.
    saturation: (f64, f64, f64),
}

const VIVID: (f64, f64, f64) = (0.35, 1.0, 1.0);
const MUTED: (f64, f64, f64) = (0.0, 0.3, 0.4);
const DARK: (f64, f64, f64) = (0.0, 0.26, 0.45);
const NORMAL: (f64, f64, f64) = (0.3, 0.5, 0.7);
const LIGHT: (f64, f64, f64) = (0.55, 0.74, 1.0);

fn score(wanted: &Wanted, [_, s, l]: [f64; 3], population: f64) -> f64 {
    let parts = [
        (1.0 - (s - wanted.saturation.1).abs(), 3.0),
        (1.0 - (l - wanted.light.1).abs(), 6.5),
        (population, 0.5),
    ];
    let counted = parts.iter().filter(|(value, _)| *value != 0.0);
    let (sum, weight) = counted.fold((0.0, 0.0), |(s, w), (v, by)| (s + v * by, w + by));
    sum / weight
}

fn choose(swatches: &[Swatch]) -> Vec<Swatch> {
    let most = swatches.iter().map(|s| s.population).fold(0.0, f64::max);
    let mut taken: Vec<usize> = Vec::new();
    let mut find = |light, saturation| -> Option<Swatch> {
        let wanted = Wanted { light, saturation };
        let within = |v: f64, (low, _, high): (f64, f64, f64)| v >= low && v <= high;
        let mut best: Option<(usize, f64)> = None;
        for (i, swatch) in swatches.iter().enumerate() {
            let hsl = swatch.hsl();
            if within(hsl[1], saturation) && within(hsl[2], light) && !taken.contains(&i) {
                let value = score(&wanted, hsl, swatch.population / most);
                if best.is_none_or(|(_, top)| value > top) {
                    best = Some((i, value));
                }
            }
        }
        let (i, _) = best?;
        taken.push(i);
        Some(Swatch {
            rgb: swatches[i].rgb,
            population: swatches[i].population,
        })
    };

    let mut vibrant = find(NORMAL, VIVID);
    let mut light_vibrant = find(LIGHT, VIVID);
    let mut dark_vibrant = find(DARK, VIVID);
    let mut muted = find(NORMAL, MUTED);
    let mut light_muted = find(LIGHT, MUTED);
    let mut dark_muted = find(DARK, MUTED);

    // Fill the gaps from what was found.
    let at = |from: &Option<Swatch>, l: f64| from.as_ref().map(|s| s.at_lightness(l));
    if vibrant.is_none() && dark_vibrant.is_none() && light_vibrant.is_none() {
        dark_vibrant = at(&dark_muted, DARK.1);
        // The original makes a dark one here too, rather than a light one.
        if light_muted.is_some() {
            dark_vibrant = at(&light_muted, DARK.1);
        }
    }
    if vibrant.is_none() {
        vibrant = at(&dark_vibrant, NORMAL.1).or_else(|| at(&light_vibrant, NORMAL.1));
    }
    dark_vibrant = dark_vibrant.or_else(|| at(&vibrant, DARK.1));
    light_vibrant = light_vibrant.or_else(|| at(&vibrant, LIGHT.1));
    // Lightness 0.3 is the original's "muted saturation", used as a lightness.
    muted = muted.or_else(|| at(&vibrant, MUTED.1));
    dark_muted = dark_muted.or_else(|| at(&dark_vibrant, MUTED.1));
    light_muted = light_muted.or_else(|| at(&light_vibrant, MUTED.1));

    [
        vibrant,
        dark_vibrant,
        light_vibrant,
        muted,
        dark_muted,
        light_muted,
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blue_rounds_with_the_whole_number() {
        let swatch = Swatch {
            rgb: [68.0, 68.0, 186.99999999999997],
            population: 0.0,
        };
        assert_eq!(swatch.hex(), "#4444bb");
    }

    #[test]
    fn white_and_clear_pixels_have_no_palette() {
        assert!(quantize(&[255, 255, 255, 0, 10, 20, 30, 0]).is_empty());
        assert!(choose(&[]).is_empty());
    }
}
