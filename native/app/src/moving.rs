//! Animated pictures, played as Chromium plays them. Frames are read a few ahead of when they're
//! due, away from the window, so even a long one takes little memory.

use std::fs::File;
use std::io::{BufReader, Seek as _};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::channel::mpsc::Sender;
use futures::{SinkExt as _, StreamExt as _, executor::block_on};
use gpui::{App, AppContext as _, Entity, RenderImage, Task};
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::LoopCount;
use image::{AnimationDecoder, Frames, RgbaImage, imageops};
use smallvec::smallvec;

use crate::pictures::window_colors;

/// One frame, and how long it stays.
type Shown = (Arc<RenderImage>, Duration);

/// How many frames wait their turn.
const AHEAD: usize = 3;

/// A picture that's playing, for as long as this is kept.
pub struct Moving {
    /// What to show now. A still never has one.
    pub frame: Option<Arc<RenderImage>>,
    wish: Arc<Mutex<Wish>>,
    _playing: Task<()>,
}

/// How to play one, which can change as it does.
#[derive(Clone, Copy)]
struct Wish {
    /// The screen pixels it's shown in.
    within: (u32, u32),
    /// Goes on after the times the file says to repeat.
    forever: bool,
}

impl Moving {
    pub fn new(
        path: PathBuf,
        kind: String,
        within: (u32, u32),
        forever: bool,
        cx: &mut App,
    ) -> Entity<Self> {
        let (say, mut frames) = futures::channel::mpsc::channel(AHEAD);
        let wish = Arc::new(Mutex::new(Wish { within, forever }));
        let wanted = wish.clone();
        std::thread::spawn(move || {
            if let Err(e) = play(&path, &kind, &wanted, say) {
                log::warn!("couldn't play {}: {e:#}", path.display());
            }
        });
        cx.new(|cx| {
            cx.on_release(|this: &mut Self, cx| {
                if let Some(last) = this.frame.take() {
                    cx.drop_image(last, None);
                }
            })
            .detach();
            let _playing = cx.spawn(async move |this, cx| {
                let mut due = Instant::now();
                while let Some((frame, stays)) = frames.next().await {
                    let now = Instant::now();
                    if due > now {
                        cx.background_executor().timer(due - now).await;
                    } else {
                        // Behind, by the time it took to read. It doesn't hurry to make up for it.
                        due = now;
                    }
                    due += stays;
                    let shown = this.update(cx, |this, cx| {
                        if let Some(old) = this.frame.replace(frame) {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                    });
                    if shown.is_err() {
                        return;
                    }
                }
            });
            Self {
                frame: None,
                wish,
                _playing,
            }
        })
    }

    /// Goes on from where it is, from the next frame that's read.
    pub fn change(&self, within: (u32, u32), forever: bool) {
        *self.wish.lock().expect("never poisoned") = Wish { within, forever };
    }
}

/// Whether this kind of file can move at all.
pub fn may_move(kind: &str) -> bool {
    matches!(kind, "gif" | "webp" | "png")
}

/// The frames once through, and how many times that is. `None` if it's a still.
fn frames(path: &Path, kind: &str) -> Result<Option<(Frames<'static>, LoopCount)>> {
    let mut file = BufReader::new(File::open(path)?);
    let head = {
        use std::io::Read as _;
        let mut head = [0; 12];
        let read = file.read(&mut head)?;
        file.rewind()?;
        head[..read].to_vec()
    };
    // What it is rather than what it's called, as browsers go by.
    let (gif, webp) = (head.starts_with(b"GIF8"), head.get(8..12) == Some(b"WEBP"));
    if gif {
        return Ok(Some((GifDecoder::new(file)?.into_frames(), times(path)?)));
    }
    if webp {
        let decoder = WebPDecoder::new(file)?;
        let times = decoder.loop_count();
        return Ok(decoder
            .has_animation()
            .then(|| (decoder.into_frames(), times)));
    }
    if kind == "png" {
        let decoder = PngDecoder::new(file)?;
        if decoder.is_apng()? {
            let decoder = decoder.apng()?;
            let times = decoder.loop_count();
            return Ok(Some((decoder.into_frames(), times)));
        }
    }
    Ok(None)
}

/// How often a GIF is shown, from what Netscape's extension says. Without one it's shown once, and one
/// that says to repeat twice is shown three times.
fn times(path: &Path) -> Result<LoopCount> {
    use std::io::Read as _;
    let mut start = vec![];
    File::open(path)?.take(1 << 20).read_to_end(&mut start)?;
    let finite = |n: u32| LoopCount::Finite(NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN));
    let after = |name: &[u8]| {
        start
            .windows(name.len())
            .position(|w| w == name)
            .map(|n| n + name.len())
    };
    let said = after(b"NETSCAPE2.0").or_else(|| after(b"ANIMEXTS1.0"));
    Ok(match said.and_then(|n| start.get(n..n + 4)) {
        Some([3, 1, 0, 0]) => LoopCount::Infinite,
        Some([3, 1, low, high]) => finite(u32::from(u16::from_le_bytes([*low, *high])) + 1),
        _ => finite(1),
    })
}

/// Sends frames until there are no more to show or no one's looking. Nothing is sent for a still.
fn play(path: &Path, kind: &str, wish: &Mutex<Wish>, mut to: Sender<Shown>) -> Result<()> {
    let wish = || *wish.lock().expect("never poisoned");
    let mut round = 0;
    loop {
        let Some((frames, times)) = frames(path, kind)? else {
            return Ok(());
        };
        let mut held = None;
        let mut count = 0;
        for frame in frames {
            // The rest of one that's cut short is lost, not all of it.
            let Ok(frame) = frame else { break };
            let (ms, of) = frame.delay().numer_denom_ms();
            let delay = Duration::from_secs_f64(f64::from(ms) / f64::from(of.max(1)) / 1000.);
            // Every browser takes this little to mean no one chose it.
            let delay = if delay <= Duration::from_millis(10) {
                Duration::from_millis(100)
            } else {
                delay
            };
            let ready = (render(frame.into_buffer(), wish().within), delay);
            count += 1;
            // One frame alone is a still.
            if let Some(first) = held.replace(ready)
                && block_on(to.send(first)).is_err()
            {
                return Ok(());
            }
        }
        if count < 2 {
            return Ok(());
        }
        if let Some(last) = held
            && block_on(to.send(last)).is_err()
        {
            return Ok(());
        }
        round += 1;
        if !wish().forever && matches!(times, LoopCount::Finite(n) if round >= n.get()) {
            return Ok(());
        }
    }
}

fn render(frame: RgbaImage, within: (u32, u32)) -> Arc<RenderImage> {
    let (w, h) = frame.dimensions();
    let over = (w as f32 / within.0 as f32).max(h as f32 / within.1 as f32);
    // The screen does well enough down to half.
    let frame = if over > 2. {
        let to = |length: u32| ((length as f32 / over).round() as u32).max(1);
        imageops::resize(&frame, to(w), to(h), imageops::FilterType::Triangle)
    } else {
        frame
    };
    let (w, h) = frame.dimensions();
    let buffer = RgbaImage::from_raw(w, h, window_colors(frame.as_raw())).expect("the same size");
    Arc::new(RenderImage::new(smallvec![image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_plays_once_can_go_on() {
        let mut gif = vec![];
        let frames =
            [0, 255].map(|v| image::Frame::new(RgbaImage::from_pixel(4, 4, [v, v, v, 255].into())));
        image::codecs::gif::GifEncoder::new(&mut gif)
            .encode_frames(frames)
            .unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), gif).unwrap();
        let count = |forever| {
            let (say, frames) = futures::channel::mpsc::channel(AHEAD);
            let path = file.path().to_path_buf();
            let within = (4, 4);
            let wish = Mutex::new(Wish { within, forever });
            std::thread::spawn(move || play(&path, "gif", &wish, say).unwrap());
            block_on(frames.take(7).count())
        };
        assert_eq!((count(false), count(true)), (2, 7));
    }
}
