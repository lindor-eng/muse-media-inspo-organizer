//! The few libvips calls Muse needs, from the same build of libvips that Muse 1.6.0's `sharp`
//! uses, so pictures come out the same. It's opened when first needed rather than linked, so
//! nothing has to be installed to compile Muse.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use anyhow::{Result, anyhow, bail};
use libloading::Library;

#[repr(C)]
pub struct VipsImage(c_void);

/// The start of a `VipsArea`.
#[repr(C)]
struct Area {
    data: *const u8,
    length: usize,
}

pub const B_W: c_int = 1;
pub const CMYK: c_int = 15;
pub const LABS: c_int = 21;
pub const SRGB: c_int = 22;
pub const RGB16: c_int = 25;
pub const GREY16: c_int = 26;
pub const UCHAR: c_int = 0;
pub const USHORT: c_int = 2;
const SEQUENTIAL: c_int = 1;
const FAIL_ON_WARNING: c_int = 3;
const LANCZOS3: c_int = 5;
const PNG_FILTER_NONE: c_int = 8;
const BLEND_OVER: c_int = 2;
const END: *const c_char = null();

type Unary = unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, ...) -> c_int;
type WithInt = unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, c_int, ...) -> c_int;
type Load = unsafe extern "C" fn(*const c_char, *mut *mut VipsImage, ...) -> c_int;
type LoadBuffer = unsafe extern "C" fn(*const c_void, usize, *mut *mut VipsImage, ...) -> c_int;
type GetInt = unsafe extern "C" fn(*const VipsImage) -> c_int;

type LogHandler = extern "C" fn(*const c_char, c_int, *const c_char, *const c_void);

extern "C" fn quiet(_: *const c_char, _: c_int, _: *const c_char, _: *const c_void) {}

macro_rules! api {
    ($($name:ident: $type:ty,)*) => {
        struct Api { $($name: $type,)* }
        impl Api {
            unsafe fn load(lib: &'static Library) -> Result<Self, libloading::Error> {
                // SAFETY: the signatures are those in libvips 8.17's headers.
                unsafe { Ok(Self { $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes())?,)* }) }
            }
        }
    };
}

api! {
    vips_init: unsafe extern "C" fn(*const c_char) -> c_int,
    g_log_set_handler: unsafe extern "C" fn(*const c_char, c_int, LogHandler, *const c_void) -> u32,
    vips_cache_set_max: unsafe extern "C" fn(c_int),
    vips_error_buffer_copy: unsafe extern "C" fn() -> *mut c_char,
    vips_foreign_find_load: unsafe extern "C" fn(*const c_char) -> *const c_char,
    vips_foreign_find_load_buffer: unsafe extern "C" fn(*const c_void, usize) -> *const c_char,
    vips_image_new_from_file: unsafe extern "C" fn(*const c_char, ...) -> *mut VipsImage,
    vips_image_new_from_buffer:
        unsafe extern "C" fn(*const c_void, usize, *const c_char, ...) -> *mut VipsImage,
    vips_image_get_width: GetInt,
    vips_image_get_height: GetInt,
    vips_image_get_bands: GetInt,
    vips_image_get_format: GetInt,
    vips_image_get_interpretation: GetInt,
    vips_image_hasalpha: GetInt,
    vips_image_get_typeof: unsafe extern "C" fn(*const VipsImage, *const c_char) -> usize,
    vips_image_write_to_memory: unsafe extern "C" fn(*mut VipsImage, *mut usize) -> *mut c_void,
    vips_jpegload: Load,
    vips_webpload: Load,
    vips_svgload: Load,
    vips_jpegload_buffer: LoadBuffer,
    vips_webpload_buffer: LoadBuffer,
    vips_svgload_buffer: LoadBuffer,
    vips_colourspace: WithInt,
    vips_cast: WithInt,
    vips_icc_transform: unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, *const c_char, ...) -> c_int,
    vips_premultiply: Unary,
    vips_unpremultiply: Unary,
    vips_flatten: Unary,
    vips_resize: unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, c_double, ...) -> c_int,
    vips_extract_area:
        unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, c_int, c_int, c_int, c_int, ...) -> c_int,
    vips_extract_band: WithInt,
    vips_array_double_new: unsafe extern "C" fn(*const c_double, c_int) -> *mut c_void,
    vips_area_unref: unsafe extern "C" fn(*mut c_void),
    vips_webpsave: unsafe extern "C" fn(*mut VipsImage, *const c_char, ...) -> c_int,
    vips_call: unsafe extern "C" fn(*const c_char, ...) -> c_int,
    vips_black: unsafe extern "C" fn(*mut *mut VipsImage, c_int, c_int, ...) -> c_int,
    vips_copy: Unary,
    vips_bandjoin_const1: unsafe extern "C" fn(*mut VipsImage, *mut *mut VipsImage, c_double, ...) -> c_int,
    vips_array_int_new: unsafe extern "C" fn(*const c_int, c_int) -> *mut c_void,
    vips_composite: unsafe extern "C" fn(*mut *mut VipsImage, *mut *mut VipsImage, c_int, *mut c_int, ...) -> c_int,
    g_object_unref: unsafe extern "C" fn(*mut c_void),
    g_free: unsafe extern "C" fn(*mut c_void),
}

/// Beside the app when packaged; in the Electron version's dependencies while developing.
fn library_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MUSE_LIBVIPS") {
        return path.into();
    }
    let name = if cfg!(windows) {
        "libvips-42.dll"
    } else {
        "libvips-cpp.8.17.3.dylib"
    };
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().unwrap_or(Path::new("."));
    [dir.join("../Frameworks").join(name), dir.join(name)]
        .into_iter()
        .find(|path| path.exists())
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../node_modules/@img/sharp-libvips-darwin-arm64/lib")
                .join(name)
        })
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let path = library_path();
        // SAFETY: this is libvips, whose initialisers are safe to run; it's never unloaded.
        unsafe {
            let lib = Library::new(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let api = Api::load(Box::leak(Box::new(lib))).map_err(|e| e.to_string())?;
            if (api.vips_init)(c"muse".as_ptr()) != 0 {
                return Err("libvips didn't start".into());
            }
            // Problems come back as errors; it needn't also write them to the console.
            (api.g_log_set_handler)(c"VIPS".as_ptr(), 1 << 4, quiet, null());
            // Muse never repeats an operation, and a cached file can go stale.
            (api.vips_cache_set_max)(0);
            Ok(api)
        }
    })
    .as_ref()
    .map_err(|e| anyhow!("pictures can't be read: {e}"))
}

fn last_error(api: &Api) -> anyhow::Error {
    // SAFETY: returns a copy that is ours to free, and clears the buffer.
    unsafe {
        let text = (api.vips_error_buffer_copy)();
        let message = CStr::from_ptr(text).to_string_lossy().trim().to_owned();
        (api.g_free)(text.cast());
        anyhow!(message)
    }
}

#[derive(Clone, Copy)]
pub enum Source<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Jpeg,
    Webp,
    Svg,
    /// Formats that can hold several pictures, of which Muse reads the first.
    Paged,
    Other,
}

/// How to reopen a picture smaller than it is, which is much faster than shrinking it later.
#[derive(Clone, Copy)]
pub enum Reload {
    JpegShrink(c_int),
    Scale(f64),
}

fn c_path(path: &Path) -> Result<CString> {
    Ok(CString::new(
        path.to_str().ok_or_else(|| anyhow!("unreadable path"))?,
    )?)
}

/// Owns a libvips image. Work happens when the pixels are asked for, so bytes it was opened from
/// have to outlive it.
pub struct Image<'a>(
    *mut VipsImage,
    &'static Api,
    std::marker::PhantomData<&'a [u8]>,
);

impl Drop for Image<'_> {
    fn drop(&mut self) {
        // SAFETY: we hold one reference.
        unsafe { (self.1.g_object_unref)(self.0.cast()) }
    }
}

impl<'a> Image<'a> {
    fn new(ptr: *mut VipsImage, api: &'static Api) -> Result<Self> {
        if ptr.is_null() {
            return Err(last_error(api));
        }
        Ok(Self(ptr, api, std::marker::PhantomData))
    }

    fn derive(
        &self,
        op: impl FnOnce(&Api, *mut VipsImage, *mut *mut VipsImage) -> c_int,
    ) -> Result<Self> {
        let mut out = null_mut();
        if op(self.1, self.0, &mut out) != 0 {
            return Err(last_error(self.1));
        }
        Self::new(out, self.1)
    }

    pub fn open(source: Source<'a>) -> Result<(Self, Kind)> {
        let api = api()?;
        // SAFETY: strings outlive the calls, and every option list ends in null.
        unsafe {
            let path = match source {
                Source::File(path) => Some(c_path(path)?),
                Source::Bytes(_) => None,
            };
            let loader = match (source, &path) {
                (Source::Bytes(b), _) => {
                    (api.vips_foreign_find_load_buffer)(b.as_ptr().cast(), b.len())
                }
                (_, Some(path)) => (api.vips_foreign_find_load)(path.as_ptr()),
                _ => unreachable!(),
            };
            if loader.is_null() {
                return Err(last_error(api));
            }
            let loader = CStr::from_ptr(loader).to_string_lossy();
            let has = |name| loader.contains(name);
            let kind = if has("Jpeg") {
                Kind::Jpeg
            } else if has("Webp") {
                Kind::Webp
            } else if has("Svg") {
                Kind::Svg
            } else if ["Nsgif", "Tiff", "Heif", "Jp2k", "Pdf"]
                .into_iter()
                .any(has)
            {
                Kind::Paged
            } else {
                Kind::Other
            };
            let (access, fail_on) = (c"access".as_ptr(), c"fail_on".as_ptr());
            let image = match (source, &path) {
                (Source::Bytes(b), _) => (api.vips_image_new_from_buffer)(
                    b.as_ptr().cast(),
                    b.len(),
                    c"".as_ptr(),
                    access,
                    SEQUENTIAL,
                    fail_on,
                    FAIL_ON_WARNING,
                    END,
                ),
                (_, Some(path)) => (api.vips_image_new_from_file)(
                    path.as_ptr(),
                    access,
                    SEQUENTIAL,
                    fail_on,
                    FAIL_ON_WARNING,
                    END,
                ),
                _ => unreachable!(),
            };
            let image = Self::new(image, api)?;
            if image.width() as u64 * image.height() as u64 > 0x3FFF * 0x3FFF {
                bail!("Input image exceeds pixel limit");
            }
            Ok((image, kind))
        }
    }

    pub fn reopen(source: Source<'a>, kind: Kind, how: Reload) -> Result<Self> {
        let api = api()?;
        let mut out = null_mut();
        let (access, fail_on) = (c"access".as_ptr(), c"fail_on".as_ptr());
        // SAFETY: as in `open`; each option is passed as the type libvips declares for it.
        let failed = unsafe {
            match source {
                Source::File(path) => {
                    let path = c_path(path)?;
                    let load = match kind {
                        Kind::Jpeg => api.vips_jpegload,
                        Kind::Webp => api.vips_webpload,
                        _ => api.vips_svgload,
                    };
                    match how {
                        Reload::JpegShrink(by) => load(
                            path.as_ptr(),
                            &mut out,
                            access,
                            SEQUENTIAL,
                            fail_on,
                            FAIL_ON_WARNING,
                            c"shrink".as_ptr(),
                            by,
                            END,
                        ),
                        Reload::Scale(by) => load(
                            path.as_ptr(),
                            &mut out,
                            access,
                            SEQUENTIAL,
                            fail_on,
                            FAIL_ON_WARNING,
                            c"scale".as_ptr(),
                            by,
                            END,
                        ),
                    }
                }
                Source::Bytes(b) => {
                    let load = match kind {
                        Kind::Jpeg => api.vips_jpegload_buffer,
                        Kind::Webp => api.vips_webpload_buffer,
                        _ => api.vips_svgload_buffer,
                    };
                    match how {
                        Reload::JpegShrink(by) => load(
                            b.as_ptr().cast(),
                            b.len(),
                            &mut out,
                            access,
                            SEQUENTIAL,
                            fail_on,
                            FAIL_ON_WARNING,
                            c"shrink".as_ptr(),
                            by,
                            END,
                        ),
                        Reload::Scale(by) => load(
                            b.as_ptr().cast(),
                            b.len(),
                            &mut out,
                            access,
                            SEQUENTIAL,
                            fail_on,
                            FAIL_ON_WARNING,
                            c"scale".as_ptr(),
                            by,
                            END,
                        ),
                    }
                }
            }
        };
        if failed != 0 {
            return Err(last_error(api));
        }
        Self::new(out, api)
    }

    pub fn width(&self) -> i32 {
        unsafe { (self.1.vips_image_get_width)(self.0) }
    }
    pub fn height(&self) -> i32 {
        unsafe { (self.1.vips_image_get_height)(self.0) }
    }
    pub fn bands(&self) -> i32 {
        unsafe { (self.1.vips_image_get_bands)(self.0) }
    }
    pub fn format(&self) -> c_int {
        unsafe { (self.1.vips_image_get_format)(self.0) }
    }
    pub fn interpretation(&self) -> c_int {
        unsafe { (self.1.vips_image_get_interpretation)(self.0) }
    }
    pub fn has_alpha(&self) -> bool {
        unsafe { (self.1.vips_image_hasalpha)(self.0) != 0 }
    }
    pub fn is_16_bit(&self) -> bool {
        matches!(self.interpretation(), RGB16 | GREY16)
    }
    pub fn has_profile(&self) -> bool {
        unsafe { (self.1.vips_image_get_typeof)(self.0, c"icc-profile-data".as_ptr()) != 0 }
    }

    pub fn colourspace(&self, space: c_int) -> Result<Self> {
        let from = self.interpretation();
        self.derive(|v, i, o| unsafe {
            (v.vips_colourspace)(i, o, space, c"source_space".as_ptr(), from, END)
        })
    }
    pub fn cast(&self, format: c_int) -> Result<Self> {
        self.derive(|v, i, o| unsafe { (v.vips_cast)(i, o, format, END) })
    }
    /// To sRGB (P3 for 16-bit pictures), from the picture's own profile.
    /// From its own profile, to Display P3 if `wide`.
    pub fn icc_embedded(&self, wide: bool) -> Result<Self> {
        let depth: c_int = if self.is_16_bit() { 16 } else { 8 };
        let to = if wide {
            c"p3".as_ptr()
        } else {
            self.processing_profile()
        };
        self.derive(|v, i, o| unsafe {
            (v.vips_icc_transform)(
                i,
                o,
                to,
                c"embedded".as_ptr(),
                1 as c_int,
                c"depth".as_ptr(),
                depth,
                c"intent".as_ptr(),
                0 as c_int,
                END,
            )
        })
    }
    pub fn icc_from_cmyk(&self) -> Result<Self> {
        self.derive(|v, i, o| unsafe {
            (v.vips_icc_transform)(
                i,
                o,
                self.processing_profile(),
                c"input_profile".as_ptr(),
                c"cmyk".as_ptr(),
                c"intent".as_ptr(),
                0 as c_int,
                END,
            )
        })
    }
    fn processing_profile(&self) -> *const c_char {
        if self.interpretation() == RGB16 {
            c"p3".as_ptr()
        } else {
            c"srgb".as_ptr()
        }
    }
    pub fn premultiply(&self) -> Result<Self> {
        self.derive(|v, i, o| unsafe { (v.vips_premultiply)(i, o, END) })
    }
    pub fn unpremultiply(&self) -> Result<Self> {
        self.derive(|v, i, o| unsafe { (v.vips_unpremultiply)(i, o, END) })
    }
    pub fn flatten_on_white(&self) -> Result<Self> {
        let white = [if self.is_16_bit() {
            255.0 * 256.0
        } else {
            255.0
        }; 3];
        self.derive(|v, i, o| unsafe {
            let background = (v.vips_array_double_new)(white.as_ptr(), 3);
            let failed = (v.vips_flatten)(i, o, c"background".as_ptr(), background, END);
            (v.vips_area_unref)(background);
            failed
        })
    }
    pub fn resize(&self, scale: f64, vscale: f64) -> Result<Self> {
        self.derive(|v, i, o| unsafe {
            (v.vips_resize)(
                i,
                o,
                scale,
                c"vscale".as_ptr(),
                vscale,
                c"kernel".as_ptr(),
                LANCZOS3,
                END,
            )
        })
    }
    pub fn crop(&self, left: i32, top: i32, width: i32, height: i32) -> Result<Self> {
        self.derive(|v, i, o| unsafe { (v.vips_extract_area)(i, o, left, top, width, height, END) })
    }
    fn with_alpha(&self) -> Result<Self> {
        if self.has_alpha() {
            return self.derive(|v, i, o| unsafe { (v.vips_copy)(i, o, END) });
        }
        let opaque = if self.is_16_bit() { 65535.0 } else { 255.0 };
        self.derive(|v, i, o| unsafe { (v.vips_bandjoin_const1)(i, o, opaque, END) })
    }
    /// Lays pictures on black, each with its left and top.
    pub fn on_black(width: i32, height: i32, tiles: &[(Self, i32, i32)]) -> Result<Self> {
        let api = api()?;
        let mut black = null_mut();
        // SAFETY: as `derive`; the arrays are copied, and `layers` outlives the call.
        unsafe {
            if (api.vips_black)(
                &mut black,
                width,
                height,
                c"bands".as_ptr(),
                3 as c_int,
                END,
            ) != 0
            {
                return Err(last_error(api));
            }
            let black = Self::new(black, api)?
                .derive(|v, i, o| (v.vips_copy)(i, o, c"interpretation".as_ptr(), SRGB, END))?;
            let mut layers = vec![black.with_alpha()?];
            for (tile, ..) in tiles {
                layers.push(tile.with_alpha()?);
            }
            let mut pointers: Vec<_> = layers.iter().map(|l| l.0).collect();
            let count = tiles.len() as c_int;
            let mut modes = vec![BLEND_OVER; tiles.len()];
            let lefts: Vec<c_int> = tiles.iter().map(|t| t.1).collect();
            let tops: Vec<c_int> = tiles.iter().map(|t| t.2).collect();
            let x = (api.vips_array_int_new)(lefts.as_ptr(), count);
            let y = (api.vips_array_int_new)(tops.as_ptr(), count);
            let mut out = null_mut();
            let failed = (api.vips_composite)(
                pointers.as_mut_ptr(),
                &mut out,
                count + 1,
                modes.as_mut_ptr(),
                c"compositing_space".as_ptr(),
                SRGB,
                c"x".as_ptr(),
                x,
                c"y".as_ptr(),
                y,
                END,
            );
            (api.vips_area_unref)(x);
            (api.vips_area_unref)(y);
            if failed != 0 {
                Err(last_error(api))
            } else {
                Self::new(out, api)
            }
        }
    }
    pub fn first_band(&self) -> Result<Self> {
        self.derive(|v, i, o| unsafe { (v.vips_extract_band)(i, o, 0, END) })
    }

    pub fn pixels(&self) -> Result<Vec<u8>> {
        let mut len = 0;
        // SAFETY: the memory returned is `len` bytes and ours to free.
        unsafe {
            let data = (self.1.vips_image_write_to_memory)(self.0, &mut len);
            self.take(data, len)
        }
    }
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut area: *mut Area = null_mut();
        let depth: c_int = if self.is_16_bit() { 16 } else { 8 };
        // SAFETY: `pngsave_buffer` takes a picture and gives back an area, which is ours to release.
        // This build of libvips only offers it by name.
        unsafe {
            let failed = (self.1.vips_call)(
                c"pngsave_buffer".as_ptr(),
                self.0,
                &mut area as *mut *mut Area,
                c"keep".as_ptr(),
                0 as c_int,
                c"compression".as_ptr(),
                6 as c_int,
                c"filter".as_ptr(),
                PNG_FILTER_NONE,
                c"bitdepth".as_ptr(),
                depth,
                END,
            );
            if failed != 0 || area.is_null() {
                return Err(last_error(self.1));
            }
            let bytes = std::slice::from_raw_parts((*area).data, (*area).length).to_vec();
            (self.1.vips_area_unref)(area.cast());
            Ok(bytes)
        }
    }
    pub fn save_webp(&self, path: &Path, quality: c_int) -> Result<()> {
        let path = c_path(path)?;
        // SAFETY: as `open`.
        let failed = unsafe {
            (self.1.vips_webpsave)(
                self.0,
                path.as_ptr(),
                c"keep".as_ptr(),
                0 as c_int,
                c"Q".as_ptr(),
                quality,
                c"effort".as_ptr(),
                4 as c_int,
                c"alpha_q".as_ptr(),
                100 as c_int,
                END,
            )
        };
        if failed != 0 {
            Err(last_error(self.1))
        } else {
            Ok(())
        }
    }
    unsafe fn take(&self, data: *mut c_void, len: usize) -> Result<Vec<u8>> {
        if data.is_null() {
            return Err(last_error(self.1));
        }
        // SAFETY: the caller got `len` bytes from libvips at `data`.
        unsafe {
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len).to_vec();
            (self.1.g_free)(data);
            Ok(bytes)
        }
    }
}
