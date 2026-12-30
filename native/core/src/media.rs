//! What Muse can hold, told by file extension.

const IMAGES: [&str; 9] = [
    "jpg", "jpeg", "png", "gif", "webp", "svg", "tiff", "tif", "bmp",
];
/// Those ffmpeg decodes and the focus view can play.
const VIDEOS: [&str; 3] = ["mp4", "mov", "m4v"];

const TYPES: [(&str, &str); 11] = [
    ("image/jpeg", ".jpg"),
    ("image/jpg", ".jpg"),
    ("image/png", ".png"),
    ("image/gif", ".gif"),
    ("image/webp", ".webp"),
    ("image/svg+xml", ".svg"),
    ("image/tiff", ".tiff"),
    ("image/bmp", ".bmp"),
    ("video/mp4", ".mp4"),
    ("video/quicktime", ".mov"),
    ("video/x-m4v", ".m4v"),
];

/// The part after the last slash.
pub(crate) fn base(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

/// `.PNG` of `a/b.PNG`; nothing for a name that only starts with a dot.
fn ending(path: &str) -> &str {
    let name = base(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 && name != ".." => &name[dot..],
        _ => "",
    }
}

/// The extension in lower case, with its dot.
pub(crate) fn extension(path: &str) -> String {
    ending(path).to_lowercase()
}

/// The name without its extension.
pub(crate) fn stem(path: &str) -> &str {
    let name = base(path);
    name.strip_suffix(ending(name))
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

/// Whether Muse can hold files with this extension, given in lower case with its dot.
pub fn is_supported(extension: &str) -> bool {
    let bare = extension.strip_prefix('.').unwrap_or_default();
    IMAGES.contains(&bare) || VIDEOS.contains(&bare)
}

/// Whether a library row (its `file_type`) is a video.
pub fn is_video(file_type: &str) -> bool {
    VIDEOS.contains(&file_type.to_lowercase().as_str())
}

pub(crate) fn extension_for_type(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next()?.trim().to_lowercase();
    TYPES
        .iter()
        .find(|(name, _)| *name == mime)
        .map(|(_, extension)| *extension)
}

/// `0:07`, `1:23`, `1:02:03`; nothing if the length isn't known.
pub fn duration_text(duration_ms: Option<i64>) -> Option<String> {
    let seconds = (duration_ms.filter(|&ms| ms > 0)? + 500) / 1000;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    Some(if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(extension("/a.b/c.PNG"), ".png");
        assert_eq!(extension("/a.b/.png"), "");
        assert_eq!(extension("a."), ".");
        assert_eq!(stem("x/tar.gz.zip"), "tar.gz");
        assert_eq!(stem(".zip"), ".zip");
        assert!(
            is_supported(".m4v")
                && !is_supported(".avif")
                && !is_supported("")
                && !is_supported("png")
        );
        assert!(is_video("MOV") && !is_video("gif"));
    }

    #[test]
    fn types() {
        assert_eq!(extension_for_type("Image/PNG; charset=x"), Some(".png"));
        assert_eq!(extension_for_type("image/avif"), None);
    }
}
