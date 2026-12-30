//! A looping clip played by Windows' Media Engine. GPUI can't put a native video layer under its
//! own drawing on Windows, so a thread of ours has the GPU decode and scale each frame, copies
//! it out, and GPUI draws it like any other picture.

use gpui::{AnyElement, App, ObjectFit, RenderImage, Window, div, img, prelude::*};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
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
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
        },
        Media::{MediaFoundation::*, timeBeginPeriod, timeEndPeriod},
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::{BSTR, HSTRING, IUnknown, Interface as _, Result, implement},
};

enum Command {
    Seek(f64),
    Play(bool),
    Mute(bool),
    /// The most pixels worth drawing: the window's.
    Fit(u32, u32),
}

/// What the player's thread last saw.
#[derive(Default)]
struct State {
    frame: Option<Arc<RenderImage>>,
    position: f64,
    duration: f64,
    playing: bool,
    muted: bool,
    error: Option<String>,
    size: (u32, u32),
    frames: u32,
    copying: Duration,
    slowest: Duration,
    /// The graphics card that decodes.
    adapter: String,
}

pub struct Clip {
    state: Arc<Mutex<State>>,
    commands: Sender<Command>,
    drawn: Option<Arc<RenderImage>>,
    fit: (u32, u32),
}

impl Clip {
    pub fn new(path: &Path, _window: &mut Window, _cx: &mut App) -> Self {
        Self::open(path)
    }

    fn open(path: &Path) -> Self {
        let state = Arc::new(Mutex::new(State {
            muted: true,
            ..Default::default()
        }));
        let (commands, received) = mpsc::channel();
        let (path, shared) = (path.to_owned(), state.clone());
        std::thread::Builder::new()
            .name("clip".into())
            .spawn(move || {
                if let Err(error) = play(path, &shared, received) {
                    shared.lock().unwrap().error = Some(error.to_string());
                }
            })
            .expect("a thread for the clip");
        Self {
            state,
            commands,
            drawn: None,
            fit: (0, 0),
        }
    }

    fn send(&self, command: Command) {
        // Fails only once playing has failed, which `State::error` reports.
        self.commands.send(command).ok();
    }

    /// The picture to draw this frame.
    pub fn picture(&mut self, window: &mut Window) -> AnyElement {
        let view = window.viewport_size();
        let scale = window.scale_factor();
        let fit = (
            (f32::from(view.width) * scale) as u32,
            (f32::from(view.height) * scale) as u32,
        );
        if fit != self.fit {
            self.fit = fit;
            self.send(Command::Fit(fit.0, fit.1));
        }
        let (latest, error) = {
            let state = self.state.lock().unwrap();
            (state.frame.clone(), state.error.clone())
        };
        if let Some(error) = error {
            return div().child(error).into_any_element();
        }
        if latest.as_ref().map(|f| f.id) != self.drawn.as_ref().map(|f| f.id)
            && let Some(old) = std::mem::replace(&mut self.drawn, latest)
        {
            window.drop_image(old).ok();
        }
        div()
            .size_full()
            .children(
                self.drawn
                    .clone()
                    .map(|frame| img(frame).size_full().object_fit(ObjectFit::Contain)),
            )
            .into_any_element()
    }

    pub fn showing(&self) -> bool {
        self.state.lock().unwrap().frame.is_some()
    }

    pub fn position(&self) -> f64 {
        self.state.lock().unwrap().position
    }

    pub fn duration(&self) -> f64 {
        self.state.lock().unwrap().duration
    }

    pub fn seek(&self, to: f64) {
        self.send(Command::Seek(to));
    }

    pub fn playing(&self) -> bool {
        self.state.lock().unwrap().playing
    }

    pub fn set_playing(&self, playing: bool) {
        self.send(Command::Play(playing));
    }

    pub fn muted(&self) -> bool {
        self.state.lock().unwrap().muted
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(Command::Mute(muted));
    }

    pub fn report(&self) -> String {
        let s = self.state.lock().unwrap();
        if let Some(error) = &s.error {
            return format!("the clip failed: {error}");
        }
        format!(
            "{} frames of {}x{}, {:.1} ms each to fetch, slowest {:.1}, on {}",
            s.frames,
            s.size.0,
            s.size.1,
            s.copying.as_secs_f64() * 1000. / s.frames.max(1) as f64,
            s.slowest.as_secs_f64() * 1000.,
            s.adapter,
        )
    }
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
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
        shared.lock().unwrap().adapter = String::from_utf16_lossy(&adapter.Description)
            .trim_end_matches('\0')
            .into();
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
                Ok(Command::Seek(to)) => engine.SetCurrentTime(to)?,
                Ok(Command::Play(true)) => engine.Play()?,
                Ok(Command::Play(false)) => engine.Pause()?,
                Ok(Command::Mute(muted)) => engine.SetMuted(muted)?,
                Ok(Command::Fit(width, height)) => most = (width, height),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
            }
            if let Ok(error) = failed.try_recv() {
                shared.lock().unwrap().error = Some(error);
                break Ok(());
            }
            let mut time = 0;
            // S_FALSE, "nothing new", counts as success in the safe wrapper.
            let new_frame = (engine.vtable().base__.OnVideoStreamTick)(engine.as_raw(), &mut time);
            let mut frame = None;
            if new_frame == S_OK {
                let started = Instant::now();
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
                frame = Some((Arc::new(picture), size, started.elapsed()));
            }
            let mut state = shared.lock().unwrap();
            if let Some((picture, size, took)) = frame {
                state.frame = Some(picture);
                state.size = size;
                state.frames += 1;
                state.copying += took;
                state.slowest = state.slowest.max(took);
            }
            let duration = engine.GetDuration();
            state.duration = if duration.is_finite() { duration } else { 0. };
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

    const CLIP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/red-then-blue.mp4");

    /// The middle pixel, as blue, green, red, alpha.
    fn middle(clip: &Clip) -> Option<[u8; 4]> {
        let frame = clip.state.lock().unwrap().frame.clone()?;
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
                "waited for {what}: at {:.2} of {:.2}, playing {}, middle {:?}, {}",
                clip.position(),
                clip.duration(),
                clip.playing(),
                middle(clip),
                clip.report()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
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
        let clip = Clip::open(Path::new(CLIP));
        wait(&clip, "the first frame", red);
        assert!(clip.playing() && clip.muted());
        assert!((clip.duration() - 4.).abs() < 0.2);
        clip.seek(2.5);
        wait(&clip, "blue after seeking", blue);
        assert!(clip.position() >= 2.4);
        wait(&clip, "red again after looping", red);
        assert!(clip.playing());
        clip.set_playing(false);
        wait(&clip, "the pause", |c| !c.playing());
        let paused = clip.position();
        std::thread::sleep(Duration::from_millis(300));
        assert!((clip.position() - paused).abs() < 0.05);
        clip.seek(3.);
        wait(&clip, "blue after seeking while paused", blue);
        clip.set_muted(false);
        wait(&clip, "sound", |c| !c.muted());
        clip.send(Command::Fit(160, 160));
        clip.set_playing(true);
        wait(&clip, "smaller frames", |c| {
            c.state.lock().unwrap().size == (160, 120)
        });
        println!("{}", clip.report());
    }

    #[test]
    fn a_missing_clip_reports_an_error() {
        let clip = Clip::open(Path::new("no such clip.mp4"));
        wait(&clip, "an error", |c| {
            c.state.lock().unwrap().error.is_some()
        });
    }

    #[test]
    fn frames_fit_the_window() {
        assert_eq!(fitted((3840, 2160), (1920, 1200)), (1920, 1080));
        assert_eq!(fitted((320, 240), (1920, 1200)), (320, 240));
        assert_eq!(fitted((320, 240), (0, 0)), (320, 240));
    }
}
