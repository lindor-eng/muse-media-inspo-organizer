//! Reading, shrinking and saving pictures, in the steps `sharp` 0.34 takes with its defaults, so
//! thumbnails match those Muse 1.6.0 makes.

use std::path::Path;

use anyhow::Result;

pub use crate::vips::Source;
use crate::vips::{B_W, CMYK, GREY16, Image, Kind, LABS, Reload, SRGB, UCHAR, USHORT};

/// Longest side of a grid thumbnail.
pub const THUMBNAIL_SIZE: i32 = 400;

#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    /// As large as fits in the box.
    Inside,
    /// Fills the box, cropping what sticks out.
    Cover,
    /// Stretched to the box.
    Fill,
}

#[derive(Clone, Copy)]
pub struct Resize {
    pub width: i32,
    pub height: i32,
    pub fit: Fit,
    /// Leaves pictures already smaller than the box alone.
    pub only_shrink: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Steps {
    pub resize: Option<Resize>,
    pub on_white: bool,
    pub grey: bool,
    /// Keeps colours beyond sRGB, for pictures whose profile has them.
    pub wide: bool,
}

pub struct Pixels {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub data: Vec<u8>,
    /// Display P3 rather than sRGB.
    pub wide: bool,
}

/// The size in the file, before any rotation it asks for.
pub fn dimensions(source: Source) -> Result<(i32, i32)> {
    let (image, _) = Image::open(source)?;
    Ok((image.width(), image.height()))
}

pub fn save_thumbnail(source: Source, to: &Path) -> Result<()> {
    let resize = Resize {
        width: THUMBNAIL_SIZE,
        height: THUMBNAIL_SIZE,
        fit: Fit::Inside,
        only_shrink: true,
    };
    process(
        source,
        Steps {
            resize: Some(resize),
            ..Default::default()
        },
    )?
    .0
    .save_webp(to, 80)
}

pub fn png(source: Source, steps: Steps) -> Result<Vec<u8>> {
    process(source, steps)?.0.png()
}

pub fn pixels(source: Source, steps: Steps) -> Result<Pixels> {
    let (mut image, wide) = process(source, steps)?;
    if steps.grey {
        image = image.first_band()?;
    }
    if image.format() != UCHAR {
        image = image.cast(UCHAR)?;
    }
    Ok(Pixels {
        width: image.width() as usize,
        height: image.height() as usize,
        channels: image.bands() as usize,
        data: image.pixels()?,
        wide,
    })
}

/// Pictures all `width` by `height`, in rows of `columns` on black, as a PNG.
pub fn tile(pngs: &[Vec<u8>], width: i32, height: i32, columns: usize) -> Result<Vec<u8>> {
    let mut tiles = Vec::with_capacity(pngs.len());
    for (n, png) in pngs.iter().enumerate() {
        let (tile, _) = Image::open(Source::Bytes(png))?;
        tiles.push((
            tile,
            (n % columns) as i32 * width,
            (n / columns) as i32 * height,
        ));
    }
    let rows = pngs.len().div_ceil(columns) as i32;
    Image::on_black(columns as i32 * width, rows * height, &tiles)?.png()
}

/// How many times smaller each side has to become.
fn shrink(width: i32, height: i32, to: Resize) -> (f64, f64) {
    let (width, height) = (f64::from(width), f64::from(height));
    let (mut h, mut v) = (width / f64::from(to.width), height / f64::from(to.height));
    match to.fit {
        Fit::Inside => (h, v) = (h.max(v), h.max(v)),
        Fit::Cover => (h, v) = (h.min(v), h.min(v)),
        Fit::Fill => {}
    }
    if to.only_shrink {
        (h, v) = (h.max(1.0), v.max(1.0));
    }
    (h.min(width), v.min(height))
}

/// Whether to have the decoder do some of the shrinking.
fn reload(kind: Kind, shrink: f64) -> Option<Reload> {
    match kind {
        Kind::Jpeg => {
            let mut by = [8, 4, 2]
                .into_iter()
                .find(|by| shrink >= f64::from(*by))
                .unwrap_or(1);
            // libjpeg rounds sizes badly when it does the whole job.
            if by > 1 && shrink as i32 == by {
                by /= 2;
            }
            (by > 1).then_some(Reload::JpegShrink(by))
        }
        Kind::Webp if shrink > 1.0 => Some(Reload::Scale(1.0 / shrink)),
        Kind::Svg if shrink != 1.0 => Some(Reload::Scale(1.0 / shrink)),
        _ => None,
    }
}

/// Also says whether it came out in Display P3.
fn process(source: Source, steps: Steps) -> Result<(Image, bool)> {
    let (mut image, kind) = Image::open(source)?;
    let (mut h, mut v) = (1.0, 1.0);
    if let Some(to) = steps.resize {
        (h, v) = shrink(image.width(), image.height(), to);
        if let Some(how) = reload(kind, h.min(v)) {
            image = Image::reopen(source, kind, how)?;
        }
        (h, v) = shrink(image.width(), image.height(), to);
    }

    let mut wide = false;
    if image.has_profile() && !matches!(image.interpretation(), LABS | GREY16) {
        // A broken profile is ignored, as if there were none.
        if let Ok(converted) = image.icc_embedded(steps.wide) {
            image = converted;
            wide = steps.wide;
        }
    } else if image.interpretation() == CMYK {
        image = image.icc_from_cmyk()?;
    }
    if steps.on_white && image.has_alpha() {
        image = image.flatten_on_white()?;
    }
    if steps.grey {
        image = image.colourspace(B_W)?;
    }

    if h != 1.0 || v != 1.0 {
        let format = image.format();
        let alpha = image.has_alpha();
        if alpha {
            image = image.premultiply()?.cast(format)?;
        }
        image = image.resize(1.0 / h, 1.0 / v)?;
        if let Some(to) = steps.resize.filter(|to| to.fit == Fit::Cover) {
            let (width, height) = (image.width(), image.height());
            let (w, h) = (to.width.min(width), to.height.min(height));
            if (w, h) != (width, height) {
                image = image.crop((width - w + 1) / 2, (height - h + 1) / 2, w, h)?;
            }
        }
        if alpha {
            image = image.unpremultiply()?.cast(format)?;
        }
    }

    if image.is_16_bit() {
        image = image.cast(USHORT)?;
    }
    if image.interpretation() != SRGB {
        image = image.colourspace(SRGB)?;
    }
    Ok((image, wide))
}
