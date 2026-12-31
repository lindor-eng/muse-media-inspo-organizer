//! A looping clip played by AVPlayer, in a layer GPUI composites under its own drawing.

use std::path::Path;
use std::ptr::NonNull;

use gpui::{AnyElement, App, NativeView, Window, prelude::*};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use objc2_av_foundation::{
    AVLayerVideoGravityResize, AVLayerVideoGravityResizeAspect, AVPlayerItem, AVPlayerItemStatus,
    AVPlayerLayer, AVPlayerLooper, AVPlayerLooperStatus, AVQueuePlayer,
};
use objc2_core_graphics::CGColor;
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSString, NSURL};

// SAFETY, for every `unsafe` below: AVPlayer is used on the main thread only (GPUI's entities
// never leave it, and `new` checks), through objects this struct keeps alive.
pub struct Clip {
    player: Retained<AVQueuePlayer>,
    looper: Retained<AVPlayerLooper>,
    layer: Retained<AVPlayerLayer>,
    view: NativeView,
}

impl Clip {
    /// Playing at once, without its sound. `fill` stretches it to where it's put, for places made
    /// to its shape, where a hair of black could show along an edge otherwise.
    pub fn new(path: &Path, fill: bool, window: &mut Window, cx: &mut App) -> anyhow::Result<Self> {
        let mtm = MainThreadMarker::new().expect("main thread");
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        unsafe {
            let player = AVQueuePlayer::new(mtm);
            player.setMuted(true);
            let item = AVPlayerItem::playerItemWithURL(&url, mtm);
            let looper = AVPlayerLooper::playerLooperWithPlayer_templateItem(&player, &item);
            let layer = AVPlayerLayer::playerLayerWithPlayer(Some(&player));
            layer.setBackgroundColor(Some(&CGColor::new_generic_rgb(0., 0., 0., 1.)));
            let host = NSView::new(mtm);
            host.setLayer(Some(&layer));
            host.setWantsLayer(true);
            // The view is new and has no superview, as GPUI asks.
            let view = NativeView::new(NonNull::from(&*host).cast(), window, cx)?;
            player.play();
            let clip = Self {
                player,
                looper,
                layer,
                view,
            };
            clip.set_filling(fill);
            Ok(clip)
        }
    }

    pub fn set_filling(&self, fill: bool) {
        unsafe {
            let gravity = if fill {
                AVLayerVideoGravityResize
            } else {
                AVLayerVideoGravityResizeAspect
            };
            if let Some(gravity) = gravity {
                self.layer.setVideoGravity(gravity);
            }
        }
    }

    pub fn view(&self) -> AnyElement {
        self.view.clone().into_any_element()
    }

    /// What shows at its edge while it's being resized.
    pub fn set_behind(&self, behind: gpui::Hsla, cx: &mut App) {
        self.view.set_background(behind, cx);
    }

    /// Whether there's a picture yet.
    pub fn showing(&self) -> bool {
        unsafe { self.layer.isReadyForDisplay() }
    }

    /// It's in a form this Mac can't play.
    pub fn failed(&self) -> bool {
        unsafe {
            self.looper.status() == AVPlayerLooperStatus::Failed
                || self
                    .player
                    .currentItem()
                    .is_some_and(|item| item.status() == AVPlayerItemStatus::Failed)
        }
    }

    pub fn position(&self) -> f64 {
        let at = unsafe { self.player.currentTime().seconds() };
        if at.is_finite() { at.max(0.) } else { 0. }
    }

    /// Once it's known.
    pub fn length(&self) -> Option<f64> {
        let length = unsafe { self.player.currentItem()?.duration().seconds() };
        (length.is_finite() && length > 0.).then_some(length)
    }

    /// `near` takes any picture close by, which is quick enough to follow the mouse.
    pub fn seek(&self, to: f64, near: bool) {
        unsafe {
            let time = CMTime::with_seconds(to, 600);
            let within = if near {
                CMTime::with_seconds(0.15, 600)
            } else {
                kCMTimeZero
            };
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(time, within, within);
        }
    }

    pub fn set_playing(&self, playing: bool) {
        unsafe {
            if playing {
                self.player.play()
            } else {
                self.player.pause()
            }
        }
    }

    /// 0 to 1, and none at all when muted. Only one that's heard keeps the display awake.
    pub fn set_sound(&self, volume: f32, muted: bool) {
        unsafe {
            self.player.setVolume(volume);
            self.player.setMuted(muted);
            self.player
                .setPreventsDisplaySleepDuringVideoPlayback(!muted);
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        // The looper holds on to the player.
        unsafe {
            self.player.pause();
            self.looper.disableLooping();
            self.player.removeAllItems();
        }
    }
}
