//! Decoded pictures, made away from the window at about the size they're drawn and let go of when
//! they haven't been needed for a while.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui::{App, AppContext as _, Context, Entity, Global, RenderImage, Task, Window};
use image::{ImageFormat, ImageReader};
use muse_core::pictures::{self, Fit, Pixels, Resize, Source, Steps};
use smallvec::smallvec;

use crate::theme::to_p3;

/// Which picture, and the box in screen pixels it has to fill. No box is all of it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Wanted {
    pub path: PathBuf,
    pub within: Option<(u32, u32)>,
}

impl Wanted {
    pub fn all(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            within: None,
        }
    }
}

enum Slot {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed,
}

pub enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

#[derive(Default)]
pub struct Pictures {
    held: HashMap<Wanted, (Slot, u64)>,
    clock: u64,
    /// More than are ever on screen.
    room: usize,
}

struct Shared(Entity<Pictures>);
impl Global for Shared {}

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|v| {
        let v = v as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
});
/// Finer than 8 bits needs, so nothing that was a grey stops being one.
static ENCODED: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=4095)
        .map(|v| {
            let v = v as f32 / 4095.;
            let v = if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            (v * 255.).round() as u8
        })
        .collect()
});

/// Red, green, blue and alpha in sRGB as [`for_window`] has them.
pub fn window_colors(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    let mut last = ([0u8; 3], [0u8; 3]);
    for p in rgba.as_chunks::<4>().0 {
        let rgb = [p[0], p[1], p[2]];
        if rgb != last.0 {
            last = (rgb, widened(rgb));
        }
        let [r, g, b] = last.1;
        out.extend([b, g, r, p[3]]);
    }
    out
}

fn widened([r, g, b]: [u8; 3]) -> [u8; 3] {
    if r == g && g == b {
        return [r, g, b];
    }
    let linear = [r, g, b].map(|v| LINEAR[v as usize]);
    to_p3(linear).map(|v| ENCODED[(v.clamp(0., 1.) * 4095.).round() as usize])
}

/// The blue, green, red and alpha GPUI takes, in the window's Display P3.
fn for_window(pixels: &Pixels) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.width * pixels.height * 4);
    let mut last = ([0u8; 3], [0u8; 3]);
    for p in pixels.data.chunks_exact(pixels.channels) {
        let (rgb, a) = match *p {
            [v] => ([v; 3], 255),
            [v, a] => ([v; 3], a),
            [r, g, b] => ([r, g, b], 255),
            [r, g, b, a, ..] => ([r, g, b], a),
            [] => unreachable!("chunks aren't empty"),
        };
        if rgb != last.0 {
            let wide = if pixels.wide { rgb } else { widened(rgb) };
            last = (rgb, wide);
        }
        let [r, g, b] = last.1;
        out.extend([b, g, r, a]);
    }
    out
}

/// A BMP as a PNG. A browser shows them, but libvips can't read them, so they've no thumbnail either.
pub fn bitmap(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    let mut start = [0; 2];
    if File::open(path)?.read_exact(&mut start).is_err() || start != *b"BM" {
        return Ok(None);
    }
    let mut png = Cursor::new(vec![]);
    ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?
        .write_to(&mut png, ImageFormat::Png)?;
    Ok(Some(png.into_inner()))
}

pub fn decode(wanted: &Wanted) -> anyhow::Result<Arc<RenderImage>> {
    // Drawings are as sharp as they're asked to be, and a browser always asks.
    let drawing = (wanted.path.extension()).is_some_and(|end| end.eq_ignore_ascii_case("svg"));
    let within = wanted.within.or(drawing.then_some((1600, 1600)));
    let resize = within.map(|(width, height)| Resize {
        width: width as i32,
        height: height as i32,
        fit: Fit::Inside,
        only_shrink: !drawing,
    });
    let bitmap = bitmap(&wanted.path)?;
    let source = bitmap
        .as_deref()
        .map_or(Source::File(&wanted.path), Source::Bytes);
    let pixels = pictures::pixels(
        source,
        Steps {
            resize,
            wide: true,
            ..Default::default()
        },
    )?;
    let (width, height) = (pixels.width as u32, pixels.height as u32);
    let buffer = image::RgbaImage::from_raw(width, height, for_window(&pixels))
        .expect("four bytes for each");
    Ok(Arc::new(RenderImage::new(smallvec![image::Frame::new(
        buffer
    )])))
}

impl Pictures {
    pub fn setup(cx: &mut App) {
        let shared = cx.new(|_| Self::default());
        cx.set_global(Shared(shared));
    }

    /// The picture if it's ready, starting on it if it isn't. Whoever is drawing draws again then.
    pub fn get(wanted: &Wanted, window: &mut Window, cx: &mut App) -> Picture {
        let shared = cx.global::<Shared>().0.clone();
        let view = window.current_view();
        shared.update(cx, |this, cx| this.find(wanted, view, window, cx))
    }

    /// Says how many are on screen at once, so none of them is let go of.
    pub fn make_room(count: usize, cx: &mut App) {
        let shared = cx.global::<Shared>().0.clone();
        shared.update(cx, |this, _| this.room = this.room.max(count));
    }

    fn find(
        &mut self,
        wanted: &Wanted,
        view: gpui::EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picture {
        self.clock += 1;
        if let Some((slot, used)) = self.held.get_mut(wanted) {
            *used = self.clock;
            return match slot {
                Slot::Ready(image) => Picture::Ready(image.clone()),
                Slot::Loading(_) => Picture::Loading,
                Slot::Failed => Picture::Failed,
            };
        }
        let decoding = cx.background_spawn({
            let wanted = wanted.clone();
            async move { decode(&wanted) }
        });
        let key = wanted.clone();
        let task = cx.spawn(async move |this, cx| {
            let slot = match decoding.await {
                Ok(image) => Slot::Ready(image),
                Err(e) => {
                    log::warn!("couldn't show {}: {e:#}", key.path.display());
                    Slot::Failed
                }
            };
            this.update(cx, |this, cx| {
                if let Some(held) = this.held.get_mut(&key) {
                    held.0 = slot;
                }
                cx.notify();
            })
            .ok();
            cx.update(|cx| cx.notify(view));
        });
        self.held
            .insert(wanted.clone(), (Slot::Loading(task), self.clock));
        self.let_go(window);
        Picture::Loading
    }

    fn let_go(&mut self, window: &mut Window) {
        let room = self.room.max(300);
        // A quarter at a time, so this isn't done for every new picture.
        if self.held.len() <= room + room / 4 {
            return;
        }
        let mut oldest: Vec<_> = self
            .held
            .iter()
            .map(|(wanted, (_, used))| (*used, wanted.clone()))
            .collect();
        oldest.sort_unstable_by_key(|(used, _)| *used);
        for (_, wanted) in oldest.into_iter().take(self.held.len() - room) {
            if let Some((Slot::Ready(image), _)) = self.held.remove(&wanted) {
                window.drop_image(image).ok();
            }
        }
    }
}
