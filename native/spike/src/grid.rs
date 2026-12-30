//! 10,000 tiles laid out like Muse's grid (fixed height, natural width, wrapped rows). Only
//! visible rows exist, thumbnails decode off the main thread, and the oldest are dropped.

use crate::drops::Dropped;
use gpui::{
    Context, ExternalDragPayload, FileDragPaths, RenderImage, Task, UniformListScrollHandle,
    Window, div, img, prelude::*, px, rgb, uniform_list,
};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const TILES: usize = 10_000;
const TILE_HEIGHT: f32 = 192.;
const GAP: f32 = 12.;
/// Decoded thumbnails kept: a few screens' worth.
const CACHE_LIMIT: usize = 300;
/// Rows decoded beyond each edge of the window, so pictures are ready when they scroll in.
const ROWS_AHEAD: usize = 6;

/// Which parts of the approach are on, to see what each one is worth.
#[derive(Clone, Copy, PartialEq)]
enum Variant {
    /// No pictures: what layout and drawing cost by themselves.
    Blank,
    /// Decode a picture when its tile is first drawn.
    OnDemand,
    /// Decode ahead. Also limiting GPU uploads per frame was tried and made no difference.
    Ahead,
}

struct Tile {
    path: PathBuf,
    width: f32,
}

enum Slot {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct Grid {
    tiles: Vec<Tile>,
    rows: Vec<std::ops::Range<usize>>,
    laid_out_for: f32,
    cache: HashMap<usize, Slot>,
    order: VecDeque<usize>,
    scroll: UniformListScrollHandle,
    status: String,
    bench: Option<Bench>,
    variant: Variant,
}

struct Bench {
    started: Instant,
    last: Instant,
    length: Duration,
    frames: Vec<f32>,
    blank: usize,
    shown: usize,
}

/// What a dragged tile looks like under the pointer.
struct DragPreview;
impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(px(96.))
            .rounded_lg()
            .bg(rgb(0x3b82f6))
            .opacity(0.6)
    }
}

fn decode(path: &PathBuf) -> Option<Arc<RenderImage>> {
    let mut pixels = image::open(path).ok()?.into_rgba8();
    // GPUI's atlas takes BGRA.
    for p in pixels.pixels_mut() {
        p.0.swap(0, 2);
    }
    let frame = image::Frame::new(pixels);
    Some(Arc::new(RenderImage::new(smallvec::smallvec![frame])))
}

impl Grid {
    pub fn new(folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut files: Vec<_> = std::fs::read_dir(&folder)
            .expect("readable folder")
            .flatten()
            .map(|e| e.path())
            .filter_map(|p| image::image_dimensions(&p).ok().map(|d| (p, d)))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no images in {}", folder.display());
        let tiles = (0..TILES)
            .map(|i| {
                let (path, (w, h)) = &files[i % files.len()];
                Tile {
                    path: path.clone(),
                    width: TILE_HEIGHT * *w as f32 / *h as f32,
                }
            })
            .collect();
        #[cfg(target_os = "macos")]
        crate::mac::accept_browser_drops(window, cx.weak_entity(), cx);
        #[cfg(windows)]
        crate::win::accept_drops(window, cx.weak_entity(), cx);
        let bench = std::env::var("MUSE_SPIKE_BENCH")
            .ok()
            .and_then(|s| s.parse().ok())
            .map(|s| Bench {
                started: Instant::now(),
                last: Instant::now(),
                length: Duration::from_secs_f32(s),
                frames: vec![],
                blank: 0,
                shown: 0,
            });
        Self {
            tiles,
            rows: vec![],
            laid_out_for: 0.,
            cache: HashMap::new(),
            order: VecDeque::new(),
            scroll: UniformListScrollHandle::new(),
            status: "Drop a picture from a browser, or drag a tile out".into(),
            bench,
            variant: match std::env::var("MUSE_SPIKE_VARIANT").as_deref() {
                Ok("blank") => Variant::Blank,
                Ok("ondemand") => Variant::OnDemand,
                _ => Variant::Ahead,
            },
        }
    }

    pub fn dropped(&mut self, what: Dropped, cx: &mut Context<Self>) {
        println!("drop: {what}");
        self.status = what.to_string();
        cx.notify();
    }

    fn lay_out(&mut self, width: f32) {
        if self.laid_out_for == width {
            return;
        }
        self.laid_out_for = width;
        self.rows.clear();
        let (mut start, mut x) = (0, 0.);
        for (i, tile) in self.tiles.iter().enumerate() {
            if i > start && x + tile.width > width {
                self.rows.push(start..i);
                (start, x) = (i, 0.);
            }
            x += tile.width + GAP;
        }
        self.rows.push(start..self.tiles.len());
    }

    fn thumbnail(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        if let Some(slot) = self.cache.get(&ix) {
            return match slot {
                Slot::Ready(image) => Some(image.clone()),
                Slot::Loading(_) | Slot::Failed => None,
            };
        }
        let path = self.tiles[ix].path.clone();
        let decoded = cx.background_executor().spawn(async move { decode(&path) });
        let task = cx.spawn(async move |this, cx| {
            let image = decoded.await;
            this.update(cx, |this, cx| {
                this.cache
                    .insert(ix, image.map_or(Slot::Failed, Slot::Ready));
                cx.notify();
            })
            .ok();
        });
        self.cache.insert(ix, Slot::Loading(task));
        self.order.push_back(ix);
        while self.order.len() > CACHE_LIMIT {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(Slot::Ready(image)) = self.cache.remove(&old) {
                window.drop_image(image).ok();
            }
        }
        None
    }

    /// Decodes the rows around the visible ones.
    fn decode_ahead(
        &mut self,
        visible: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.variant != Variant::Ahead {
            return;
        }
        let first = visible.start.saturating_sub(ROWS_AHEAD);
        let last = (visible.end + ROWS_AHEAD).min(self.rows.len());
        // Visible and below first, then above: scrolling down is the common direction.
        for row in (visible.start..last).chain((first..visible.start).rev()) {
            for ix in self.rows[row].clone() {
                self.thumbnail(ix, window, cx);
            }
        }
    }

    fn step_bench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows.len();
        let Some(bench) = &mut self.bench else { return };
        let now = Instant::now();
        // The first second is launch, not scrolling.
        if now - bench.started > Duration::from_secs(1) {
            bench.frames.push((now - bench.last).as_secs_f32() * 1000.);
        }
        bench.last = now;
        let t = (now - bench.started).as_secs_f32() / bench.length.as_secs_f32();
        if t >= 1. {
            let mut f = std::mem::take(&mut bench.frames);
            f.sort_by(f32::total_cmp);
            let at = |q: f32| f[((f.len() - 1) as f32 * q) as usize];
            println!(
                "{:.0} fps | median {:.1} ms | p95 {:.1} | p99 {:.1} | worst {:.1} | tiles drawn blank {:.1}%",
                f.len() as f32 * 1000. / f.iter().sum::<f32>(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.),
                100. * bench.blank as f32 / bench.shown.max(1) as f32
            );
            cx.quit();
            return;
        }
        // About ten rows a second: a brisk continuous scroll.
        let y = (now - bench.started).as_secs_f32() * 10. * (TILE_HEIGHT + GAP);
        let max = rows as f32 * (TILE_HEIGHT + GAP);
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(gpui::point(px(0.), px(-(y % max))));
        window.request_animation_frame();
    }
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.lay_out(f32::from(window.viewport_size().width) - 32.);
        self.step_bench(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x030712))
            .text_color(rgb(0xe5e7eb))
            .text_sm()
            .child(
                div()
                    .h_12()
                    .flex()
                    .items_center()
                    .px_4()
                    .child(self.status.clone()),
            )
            .child(
                uniform_list(
                    "grid",
                    self.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                        // The list also asks for one row by itself, to measure it.
                        if range.len() > 1 {
                            this.decode_ahead(range.clone(), window, cx);
                        }
                        range
                            .map(|row| {
                                let tiles = this.rows[row].clone();
                                div()
                                    .h(px(TILE_HEIGHT + GAP))
                                    .px_4()
                                    .flex()
                                    .gap(px(GAP))
                                    .children(tiles.map(|ix| {
                                        let thumb = (this.variant != Variant::Blank)
                                            .then(|| this.thumbnail(ix, window, cx))
                                            .flatten();
                                        if let Some(b) = &mut this.bench {
                                            b.shown += 1;
                                            b.blank += thumb.is_none() as usize;
                                        }
                                        let path = this.tiles[ix].path.clone();
                                        div()
                                            .id(ix)
                                            .h(px(TILE_HEIGHT))
                                            .w(px(this.tiles[ix].width))
                                            .flex_none()
                                            .rounded_lg()
                                            .overflow_hidden()
                                            .bg(rgb(0x1f2937))
                                            .children(
                                                thumb.map(|t| img(t).size_full().rounded_lg()),
                                            )
                                            .on_drag(path, |_path, _, _window, cx| {
                                                // GPUI hands drags to macOS itself, below.
                                                #[cfg(windows)]
                                                crate::win::drag_out(_path.clone(), _window, cx);
                                                cx.new(|_| DragPreview)
                                            })
                                            .external_drag_payload(|path: &PathBuf, _, _| {
                                                println!(
                                                    "drag left the window: {}",
                                                    path.display()
                                                );
                                                Some(ExternalDragPayload::Files(
                                                    FileDragPaths::new([(path.clone(), false)]),
                                                ))
                                            })
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1(),
            )
    }
}
