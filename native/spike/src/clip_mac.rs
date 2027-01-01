//! A looping clip played by AVPlayer, in a layer GPUI composites under its own drawing.

use gpui::{AnyElement, App, NativeView, Window, prelude::*};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use objc2_av_foundation::{AVPlayer, AVPlayerActionAtItemEnd, AVPlayerLayer};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSString, NSURL};
use std::{path::Path, ptr::NonNull};

// SAFETY, for every `unsafe` below: AVPlayer is used on the main thread only (GPUI's entities
// never leave it, and `new` checks), through objects this struct keeps alive.
pub struct Clip {
    player: Retained<AVPlayer>,
    layer: Retained<AVPlayerLayer>,
    view: NativeView,
}

fn seconds(t: CMTime) -> f64 {
    unsafe { t.seconds() }
}

impl Clip {
    pub fn new(path: &Path, window: &mut Window, cx: &mut App) -> Self {
        let mtm = MainThreadMarker::new().expect("main thread");
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        unsafe {
            let player = AVPlayer::playerWithURL(&url, mtm);
            player.setMuted(true);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::None);
            let layer = AVPlayerLayer::playerLayerWithPlayer(Some(&player));
            let host = NSView::new(mtm);
            host.setLayer(Some(&layer));
            host.setWantsLayer(true);
            // The view is new and has no superview, as GPUI asks.
            let ptr = NonNull::from(&*host).cast();
            let view = NativeView::new(ptr, window, cx).expect("macOS shows native views");
            player.play();
            Self {
                player,
                layer,
                view,
            }
        }
    }

    /// The picture to draw this frame.
    pub fn picture(&mut self, _window: &mut Window) -> AnyElement {
        let (at, of) = (self.position(), self.duration());
        if of > 0. && at >= of - 0.02 {
            self.seek(0.);
        }
        self.view.clone().into_any_element()
    }

    pub fn showing(&self) -> bool {
        unsafe { self.layer.isReadyForDisplay() }
    }

    pub fn position(&self) -> f64 {
        seconds(unsafe { self.player.currentTime() })
    }

    pub fn duration(&self) -> f64 {
        let d = unsafe { self.player.currentItem().map(|i| seconds(i.duration())) }.unwrap_or(0.);
        if d.is_finite() { d } else { 0. }
    }

    pub fn seek(&self, to: f64) {
        // Zero tolerance asks for the exact frame.
        unsafe {
            let t = CMTime::with_seconds(to, 600);
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(t, kCMTimeZero, kCMTimeZero);
        }
    }

    pub fn playing(&self) -> bool {
        unsafe { self.player.rate() > 0. }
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

    pub fn muted(&self) -> bool {
        unsafe { self.player.isMuted() }
    }

    pub fn set_muted(&self, muted: bool) {
        unsafe { self.player.setMuted(muted) }
    }

    pub fn report(&self) -> String {
        "macOS draws the video; no frames were copied".into()
    }
}
