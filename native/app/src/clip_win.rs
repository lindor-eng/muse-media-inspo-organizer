//! A looping clip played by Windows' Media Engine. GPUI can't put a native video layer under its
//! own drawing on Windows, so a thread of ours has the GPU decode and scale each frame, copies
//! it out, and GPUI draws it like any other picture.

use gpui::{
    AnyElement, App, Bounds, Corners, Hsla, Pixels, RenderImage, Window, canvas, fill, prelude::*,
    size,
};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT, S_OK},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
        },
        Media::{MediaFoundation::*, timeBeginPeriod, timeEndPeriod},
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState},
        },
    },
    core::{BSTR, HSTRING, IUnknown, Interface as _, Result, implement},
};

enum Command {
    /// The second is whether any picture close by will do.
    Seek(f64, bool),
    Play(bool),
    /// 0 to 1, and whether it's muted.
    Sound(f32, bool),
    /// The most pixels worth drawing: as many as it's shown with.
    Fit(u32, u32),
}

/// What the player's thread last saw.
#[derive(Default)]
struct State {
    frame: Option<Arc<RenderImage>>,
    position: f64,
    length: f64,
    playing: bool,
    muted: bool,
    error: Option<String>,
    size: (u32, u32),
}

/// What's drawn, which outlives any one frame of the window.
struct Shown {
    state: Arc<Mutex<State>>,
    commands: Sender<Command>,
    drawn: Cell<Option<Arc<RenderImage>>>,
    fit: Cell<(u32, u32)>,
    filling: Cell<bool>,
    behind: Cell<Hsla>,
    /// Pictures may still be on their way until then, even if it's paused.
    until: Cell<Instant>,
}

pub struct Clip(Rc<Shown>);

/// How long a picture can take to come after something is asked of a paused one.
const COMING: Duration = Duration::from_secs(2);

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Clip {
    /// Playing at once, without its sound. `fill` stretches it to where it's put, for places made
    /// to its shape, where a hair of black could show along an edge otherwise.
    pub fn new(path: &Path, fill: bool, _: &mut Window, _: &mut App) -> anyhow::Result<Self> {
        let clip = Self::open(path)?;
        clip.set_filling(fill);
        Ok(clip)
    }

    fn open(path: &Path) -> anyhow::Result<Self> {
        let state = Arc::new(Mutex::new(State {
            muted: true,
            ..Default::default()
        }));
        let (commands, received) = mpsc::channel();
        let (path, shared) = (path.to_owned(), state.clone());
        std::thread::Builder::new()
            .name("clip".into())
            .spawn(move || {
                if let Err(e) = play(path, &shared, received) {
                    log::warn!("a video can't be played: {e}");
                    lock(&shared).error = Some(e.to_string());
                }
            })?;
        Ok(Self(Rc::new(Shown {
            state,
            commands,
            drawn: Cell::default(),
            fit: Cell::default(),
            filling: Cell::new(false),
            behind: Cell::new(gpui::black()),
            until: Cell::new(Instant::now() + COMING),
        })))
    }

    fn send(&self, command: Command) {
        self.0.until.set(Instant::now() + COMING);
        // Fails only once playing has, which `failed` says.
        self.0.commands.send(command).ok();
    }

    pub fn set_filling(&self, filling: bool) {
        self.0.filling.set(filling);
    }

    /// What shows around it, and until there's a picture.
    pub fn set_behind(&self, behind: Hsla, _: &mut App) {
        self.0.behind.set(behind);
    }

    /// As large as where it's put, and drawn again as long as it changes.
    pub fn view(&self) -> AnyElement {
        let shown = self.0.clone();
        canvas(
            |_, _, _| (),
            move |place, _, window, _| shown.paint(place, window),
        )
        .size_full()
        .into_any_element()
    }

    /// Whether there's a picture yet.
    pub fn showing(&self) -> bool {
        lock(&self.0.state).frame.is_some()
    }

    /// It's in a form this computer can't play.
    pub fn failed(&self) -> bool {
        lock(&self.0.state).error.is_some()
    }

    pub fn position(&self) -> f64 {
        lock(&self.0.state).position.max(0.)
    }

    /// Once it's known.
    pub fn length(&self) -> Option<f64> {
        Some(lock(&self.0.state).length).filter(|length| *length > 0.)
    }

    /// `near` takes any picture close by, which is quick enough to follow the mouse.
    pub fn seek(&self, to: f64, near: bool) {
        self.send(Command::Seek(to, near));
    }

    pub fn set_playing(&self, playing: bool) {
        self.send(Command::Play(playing));
    }

    /// 0 to 1, and none at all when muted. Only one that's heard keeps the display awake.
    pub fn set_sound(&self, volume: f32, muted: bool) {
        self.send(Command::Sound(volume, muted));
    }
}

impl Shown {
    fn paint(&self, place: Bounds<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        let pixels = |length: Pixels| (f32::from(length) * scale).ceil().max(1.) as u32;
        let fit = (pixels(place.size.width), pixels(place.size.height));
        if self.fit.replace(fit) != fit {
            self.commands.send(Command::Fit(fit.0, fit.1)).ok();
        }
        let (latest, moving, size_of) = {
            let state = lock(&self.state);
            let moving = state.error.is_none() && (state.playing || state.frame.is_none());
            (state.frame.clone(), moving, state.size)
        };
        let before = self.drawn.replace(latest.clone());
        if let Some(before) = before
            && latest.as_ref().is_none_or(|latest| latest.id != before.id)
        {
            window.drop_image(before).ok();
        }
        window.paint_quad(fill(place, self.behind.get()));
        if let Some(picture) = latest {
            let to = if self.filling.get() {
                place
            } else {
                within(size_of, place)
            };
            if let Err(e) = window.paint_image(to, to, Corners::default(), picture, 0, false) {
                log::warn!("couldn't draw a video's picture: {e:#}");
            }
        }
        if moving || Instant::now() < self.until.get() {
            window.request_animation_frame();
        }
    }
}

/// As much of `place` as something that shape fills, in the middle of it.
fn within(shape: (u32, u32), place: Bounds<Pixels>) -> Bounds<Pixels> {
    let (width, height) = (shape.0.max(1) as f32, shape.1.max(1) as f32);
    let scale = (f32::from(place.size.width) / width).min(f32::from(place.size.height) / height);
    Bounds::centered_at(
        place.center(),
        size(gpui::px(width * scale), gpui::px(height * scale)),
    )
}

#[implement(IMFMediaEngineNotify)]
struct Notify(mpsc::Sender<String>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, kind: usize, code: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.0
                .send(format!("playback error {kind}, 0x{code:08x}"))
                .ok();
        }
        Ok(())
    }
}

/// Where frames land: on the GPU, then in memory the CPU can read.
struct Target {
    size: (u32, u32),
    texture: ID3D11Texture2D,
    readable: ID3D11Texture2D,
}

impl Target {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let on_gpu = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let on_cpu = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..on_gpu
        };
        let (mut texture, mut readable) = (None, None);
        // SAFETY: valid descriptions and places for the results.
        unsafe {
            device.CreateTexture2D(&on_gpu, None, Some(&mut texture))?;
            device.CreateTexture2D(&on_cpu, None, Some(&mut readable))?;
        }
        Ok(Self {
            size,
            texture: texture.expect("made above"),
            readable: readable.expect("made above"),
        })
    }

    fn fetch(&self, engine: &IMFMediaEngineEx, context: &ID3D11DeviceContext) -> Result<Vec<u8>> {
        let (width, height) = self.size;
        let whole = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let row = width as usize * 4;
        let mut pixels = Vec::with_capacity(row * height as usize);
        // SAFETY: while mapped, each row holds at least `row` bytes.
        unsafe {
            engine.TransferVideoFrame(&self.texture, None, &whole, None)?;
            context.CopyResource(&self.readable, &self.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.readable, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for y in 0..height as usize {
                let start = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(start, row));
            }
            context.Unmap(&self.readable, 0);
        }
        Ok(pixels)
    }
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let make = |kind, flags| {
        let (mut device, mut context) = (None, None);
        // SAFETY: valid places for the results.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        Ok((device.expect("made above"), context.expect("made above")))
    };
    // Without a usable GPU, as in a virtual machine, Windows draws in software.
    make(D3D_DRIVER_TYPE_HARDWARE, video)
        .or_else(|_| make(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
}

/// `video` made to fit in `most`, never larger than it is.
fn fitted(video: (u32, u32), most: (u32, u32)) -> (u32, u32) {
    if most.0 == 0 || most.1 == 0 {
        return video;
    }
    let scale = (most.0 as f64 / video.0 as f64)
        .min(most.1 as f64 / video.1 as f64)
        .min(1.);
    let side = |length: u32| ((length as f64 * scale).round() as u32).max(1);
    (side(video.0), side(video.1))
}

/// Plays until the `Clip` is dropped.
fn play(path: PathBuf, shared: &Mutex<State>, commands: mpsc::Receiver<Command>) -> Result<()> {
    // SAFETY: Media Foundation's documented start-up, all on this thread. The Media Engine may
    // be called from any thread, and each object outlives its use.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        // The wait below is 4 ms; Windows' default clock would stretch it to 16.
        timeBeginPeriod(1);

        let (device, context) = device()?;
        let _ = device
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.expect("made above");
        manager.ResetDevice(&device, token)?;

        let (errors, failed) = mpsc::channel();
        let notify: IMFMediaEngineNotify = Notify(errors).into();
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 3)?;
        let attributes: IMFAttributes = attributes.expect("made above");
        attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
        attributes.SetUINT32(
            &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
            DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
        )?;
        let factory: IMFMediaEngineClassFactory = CoCreateInstance(
            &CLSID_MFMediaEngineClassFactory,
            None::<&IUnknown>,
            CLSCTX_ALL,
        )?;
        let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
        engine.SetAutoPlay(true)?;
        engine.SetLoop(true)?;
        engine.SetMuted(true)?;
        // Opened by path, so no character in it has to survive being made into a URL.
        let file = MFCreateFile(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            &HSTRING::from(path.as_os_str()),
        )?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        engine.SetSourceFromByteStream(&file, &BSTR::from(&*name))?;

        let mut most = (0, 0);
        let mut target: Option<Target> = None;
        let result = loop {
            match commands.recv_timeout(Duration::from_millis(4)) {
                Ok(Command::Seek(to, near)) => {
                    let how = if near {
                        MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE
                    } else {
                        MF_MEDIA_ENGINE_SEEK_MODE_NORMAL
                    };
                    engine.SetCurrentTimeEx(to, how)?
                }
                Ok(Command::Play(true)) => engine.Play()?,
                Ok(Command::Play(false)) => engine.Pause()?,
                Ok(Command::Sound(volume, muted)) => {
                    engine.SetVolume(f64::from(volume.clamp(0., 1.)))?;
                    engine.SetMuted(muted)?;
                    // Goes with this thread when it ends.
                    SetThreadExecutionState(if muted {
                        ES_CONTINUOUS
                    } else {
                        ES_CONTINUOUS | ES_DISPLAY_REQUIRED
                    });
                }
                Ok(Command::Fit(width, height)) => most = (width, height),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
            }
            if let Ok(error) = failed.try_recv() {
                lock(shared).error = Some(error);
                break Ok(());
            }
            let mut time = 0;
            // S_FALSE, "nothing new", counts as success in the safe wrapper.
            let new_frame = (engine.vtable().base__.OnVideoStreamTick)(engine.as_raw(), &mut time);
            let mut frame = None;
            if new_frame == S_OK {
                let mut video = (0, 0);
                engine.GetNativeVideoSize(Some(&mut video.0), Some(&mut video.1))?;
                let size = fitted(video, most);
                if target.as_ref().is_none_or(|t| t.size != size) {
                    target = Some(Target::new(&device, size)?);
                }
                let pixels = target
                    .as_ref()
                    .expect("made above")
                    .fetch(&engine, &context)?;
                let pixels = image::RgbaImage::from_raw(size.0, size.1, pixels).expect("full rows");
                let picture = RenderImage::new(smallvec::smallvec![image::Frame::new(pixels)]);
                frame = Some((Arc::new(picture), size));
            }
            let mut state = lock(shared);
            if let Some((picture, size)) = frame {
                state.frame = Some(picture);
                state.size = size;
            }
            let duration = engine.GetDuration();
            state.length = if duration.is_finite() { duration } else { 0. };
            state.position = engine.GetCurrentTime();
            state.playing = !engine.IsPaused().as_bool();
            state.muted = engine.GetMuted().as_bool();
        };
        engine.Shutdown()?;
        timeEndPeriod(1);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../spike/tests/red-then-blue.mp4"
    );

    /// The middle pixel, as blue, green, red, alpha.
    fn middle(clip: &Clip) -> Option<[u8; 4]> {
        let frame = lock(&clip.0.state).frame.clone()?;
        let pixels = frame.as_bytes(0)?;
        let size = frame.size(0);
        let at = (size.height.0 / 2 * size.width.0 + size.width.0 / 2) as usize * 4;
        pixels[at..at + 4].try_into().ok()
    }

    fn wait(clip: &Clip, what: &str, done: impl Fn(&Clip) -> bool) {
        let started = Instant::now();
        while !done(clip) {
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "waited for {what}: at {:.2} of {:?}, playing {}, middle {:?}, {:?}",
                clip.position(),
                clip.length(),
                playing(clip),
                middle(clip),
                lock(&clip.0.state).error
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn playing(clip: &Clip) -> bool {
        lock(&clip.0.state).playing
    }

    fn red(clip: &Clip) -> bool {
        middle(clip).is_some_and(|[b, _, r, a]| r > 200 && b < 60 && a == 255)
    }

    fn blue(clip: &Clip) -> bool {
        middle(clip).is_some_and(|[b, _, r, a]| b > 200 && r < 60 && a == 255)
    }

    /// Two seconds of red, then two of blue.
    #[test]
    fn plays_seeks_loops_and_pauses() {
        let clip = Clip::open(Path::new(CLIP)).unwrap();
        wait(&clip, "the first frame", red);
        assert!(playing(&clip) && lock(&clip.0.state).muted);
        assert!((clip.length().unwrap() - 4.).abs() < 0.2);
        clip.seek(2.5, false);
        wait(&clip, "blue after seeking", blue);
        assert!(clip.position() >= 2.4);
        wait(&clip, "red again after looping", red);
        assert!(playing(&clip));
        clip.set_playing(false);
        wait(&clip, "the pause", |c| !playing(c));
        let paused = clip.position();
        std::thread::sleep(Duration::from_millis(300));
        assert!((clip.position() - paused).abs() < 0.05);
        clip.seek(3., false);
        wait(&clip, "blue after seeking while paused", blue);
        clip.set_sound(0.5, false);
        wait(&clip, "sound", |c| !lock(&c.0.state).muted);
        clip.send(Command::Fit(160, 160));
        clip.set_playing(true);
        wait(&clip, "smaller frames", |c| {
            lock(&c.0.state).size == (160, 120)
        });
    }

    #[test]
    fn a_missing_clip_reports_an_error() {
        let clip = Clip::open(Path::new("no such clip.mp4")).unwrap();
        wait(&clip, "an error", Clip::failed);
    }

    #[test]
    fn frames_fit_the_window() {
        assert_eq!(fitted((3840, 2160), (1920, 1200)), (1920, 1080));
        assert_eq!(fitted((320, 240), (1920, 1200)), (320, 240));
        assert_eq!(fitted((320, 240), (0, 0)), (320, 240));
    }
}
