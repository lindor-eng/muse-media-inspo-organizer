//! Where the "Send to Muse" browser extension sends what it captures. The extension fetches it, with
//! the browser's cookies, and sends the bytes: Muse never fetches an address for it, so this can't be
//! used to reach other places.
//!
//! Any web page can aim a request at this computer, so what's asked has to
//! - come from this computer, and be addressed to it by one of its own names, which a page that has
//!   had its own name pointed here can't manage;
//! - have the extension's own ID as its origin, which neither pages nor other extensions can;
//! - have a header that browsers ask permission for first, which pages are never given.

use std::io;
use std::net::SocketAddr;

use anyhow::Result;
use serde_json::json;

use crate::http::{BodyError, Request, Response, Server};
use crate::import::{Imported, Outcome};
use crate::media;
use crate::pictures::{self, Source, Steps};

/// The extension only knows this one; `MUSE_PORT` in its `background.js`.
pub const PORT: u16 = 47821;
/// Enough for a long screen recording. All of it is held in memory.
const LIMIT: u64 = 512 * 1024 * 1024;

/// Listens until it's dropped, giving `import` what arrives. Without the extension's ID, everything
/// is refused.
pub fn start(
    port: u16,
    extension: Option<String>,
    import: impl Fn(&[u8], &str) -> Result<Imported> + Send + Sync + 'static,
) -> io::Result<Server> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let origin = extension.map(|id| format!("chrome-extension://{id}"));
    Server::start(&[address], move |request| {
        let ours = origin.is_some() && request.header("origin") == origin.as_deref();
        let response = answer(request, port, ours, &import);
        match &origin {
            Some(origin) if ours && response.status != 403 => {
                response.with("access-control-allow-origin", origin.clone())
            }
            _ => response,
        }
    })
}

fn refused(status: u16, why: &str) -> Response {
    Response::json(status, &json!({ "ok": false, "error": why }))
}

fn answer(
    request: &mut Request,
    port: u16,
    ours: bool,
    import: &dyn Fn(&[u8], &str) -> Result<Imported>,
) -> Response {
    let host = request.header("host").unwrap_or_default();
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return refused(403, "Forbidden");
    }
    if request.method == "OPTIONS" {
        if !ours {
            return Response::new(403);
        }
        return Response::new(204)
            .with("access-control-allow-methods", "GET, POST")
            .with(
                "access-control-allow-headers",
                "Content-Type, X-Muse-Capture",
            )
            .with("access-control-max-age", "600");
    }
    match (request.method.as_str(), request.path()) {
        ("GET", "/v1/status") => {
            Response::json(200, &json!({ "app": "Muse", "version": crate::VERSION }))
        }
        ("POST", "/v1/capture") => {
            if !ours || request.header("x-muse-capture") != Some("1") {
                return refused(403, "Forbidden");
            }
            capture(request, import)
        }
        _ => refused(404, "Not found"),
    }
}

fn capture(request: &mut Request, import: &dyn Fn(&[u8], &str) -> Result<Imported>) -> Response {
    let sent = match request.body(LIMIT) {
        Ok(sent) if sent.is_empty() => return refused(400, "Empty file"),
        Ok(sent) => sent,
        Err(BodyError::TooLarge) => return refused(413, "File is too large to capture"),
        Err(BodyError::Lost) => return refused(400, "The file didn't all arrive"),
    };
    let name = request.query("filename").unwrap_or("capture".into());
    let kind = request.header("content-type").unwrap_or_default();
    let (bytes, filename) = match ready(sent, &name, kind) {
        Ok(ready) => ready,
        Err(kind) => return refused(415, &format!("Muse can't store {kind}")),
    };
    match import(&bytes, &filename) {
        Ok(imported) => {
            let mut said = json!({
                "ok": imported.succeeded(),
                "duplicate": imported.outcome == Outcome::Duplicate,
                "restored": imported.outcome == Outcome::Restored,
                "filename": imported.filename,
            });
            if let Outcome::Failed(why) = imported.outcome {
                said["error"] = why.into();
            }
            Response::json(200, &said)
        }
        Err(e) => {
            log::error!("couldn't import a capture: {e:#}");
            refused(500, &e.to_string())
        }
    }
}

/// Gives it a name that says what it is: addresses often don't, or say another thing than what's
/// sent. Pictures Muse can't store, mostly AVIF, become PNGs, since what was pointed at was a
/// picture and not a format. Fails with what it is.
fn ready(bytes: Vec<u8>, name: &str, content_type: &str) -> Result<(Vec<u8>, String), String> {
    let kind = content_type.split(';').next().unwrap_or_default();
    let kind = kind.trim().to_lowercase();
    let name = short_name(name);
    let named = media::extension(&name);
    let told = media::extension_for_type(&kind);
    if media::is_supported(&named) && told.is_none_or(|told| told == named) {
        return Ok((bytes, name));
    }
    let stem = media::stem(&name);
    if let Some(told) = told {
        return Ok((bytes, format!("{stem}{told}")));
    }
    // Perhaps a picture all the same.
    if !kind.starts_with("video/")
        && let Ok(png) = pictures::png(Source::Bytes(&bytes), Steps::default())
    {
        return Ok((png, format!("{stem}.png")));
    }
    Err(if kind.is_empty() {
        "this file type".into()
    } else {
        kind
    })
}

/// The last part of a path, without what file names can't have, up to 120 long.
fn short_name(name: &str) -> String {
    let last = name.trim_end_matches('/').rsplit('/').next();
    let mut clean = String::new();
    let mut units = 0;
    let mut replaced = false;
    for c in last.unwrap_or_default().chars() {
        let bad = r#"\/:*?"<>|"#.contains(c);
        // One for each run of them.
        if bad && replaced {
            continue;
        }
        replaced = bad;
        units += c.len_utf16();
        if units > 120 {
            break;
        }
        clean.push(if bad { '_' } else { c });
    }
    if clean.is_empty() {
        "capture".into()
    } else {
        clean
    }
}
