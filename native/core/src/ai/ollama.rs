//! Asking Ollama, which runs the models on this computer.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde_json::{Value, json};

use super::captions::{self, Description};
use crate::media;
use crate::pictures::{self, Fit, Resize, Source, Steps};
use crate::video::ContactSheet;

/// Sees pictures and writes about them. It has to be the `-instruct` one: the other spends its whole
/// reply thinking.
pub const VISION_MODEL: &str = "qwen3-vl:8b-instruct";
/// Turns words into the vectors searches compare.
pub const EMBED_MODEL: &str = "nomic-embed-text";

/// Large enough to read the words in a screenshot.
const PICTURE_SIZE: i32 = 1024;
/// Each frame gets a third of the width.
const SHEET_SIZE: i32 = 1536;

#[derive(Clone)]
pub struct Ollama {
    address: String,
    agent: ureq::Agent,
}

/// What a moodboard brief asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Brief {
    /// Its separate themes, at most three.
    pub themes: Vec<String>,
    /// What it says to leave out, in lower case.
    pub exclusions: Vec<String>,
    /// Names and `#rrggbb`s.
    pub colors: Vec<(String, String)>,
    pub monochrome: bool,
}

/// How the download of a model is going.
#[derive(Clone, Debug, PartialEq)]
pub struct Pull {
    pub status: String,
    /// In bytes, of the part being downloaded; 0 when it isn't downloading.
    pub total: u64,
    pub completed: u64,
}

impl Ollama {
    /// `address` is like `http://127.0.0.1:11434`.
    pub fn new(address: impl Into<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .timeout_connect(Some(Duration::from_secs(10)))
            // Nothing comes back until the model has finished.
            .timeout_recv_response(Some(Duration::from_secs(300)))
            .build()
            .into();
        Self {
            address: address.into(),
            agent,
        }
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let mut response = self
            .agent
            .post(format!("{}{path}", self.address))
            .header("content-type", "application/json")
            .send(serde_json::to_string(body)?)?;
        if !response.status().is_success() {
            let why = response.body_mut().read_to_string().unwrap_or_default();
            bail!("Ollama error: {} {why}", response.status().as_u16());
        }
        Ok(response
            .body_mut()
            .with_config()
            .limit(u64::MAX)
            .read_json()?)
    }

    fn generate(&self, body: &Value) -> Result<String> {
        let reply = self.post("/api/generate", body)?;
        Ok(reply["response"]
            .as_str()
            .context("Ollama's reply had nothing in it")?
            .to_owned())
    }

    /// `127.0.0.1:11434`.
    pub(crate) fn host(&self) -> &str {
        self.address
            .split_once("//")
            .map_or(&self.address, |(_, host)| host)
    }

    /// The models it has, or None if it isn't running.
    fn models(&self) -> Option<Value> {
        let mut response = self
            .agent
            .get(format!("{}/api/tags", self.address))
            .config()
            // It answers this at once, or is stuck.
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .call()
            .ok()
            .filter(|response| response.status().is_success())?;
        // That it answers is enough to be running.
        Some(response.body_mut().read_json().unwrap_or_default())
    }

    pub fn is_running(&self) -> bool {
        self.models().is_some()
    }

    pub fn has_model(&self, model: &str) -> bool {
        let Some(models) = self.models() else {
            return false;
        };
        models["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["name"].as_str())
            .any(|name| {
                name.strip_prefix(model)
                    .is_some_and(|tag| tag.is_empty() || tag.starts_with(':'))
            })
    }

    /// Downloads a model, or what's new of it.
    pub fn pull(&self, model: &str, mut progress: impl FnMut(Pull)) -> Result<()> {
        let body = json!({ "model": model, "stream": true });
        let mut response = self
            .agent
            .post(format!("{}/api/pull", self.address))
            .header("content-type", "application/json")
            .send(serde_json::to_string(&body)?)?;
        if !response.status().is_success() {
            let why = response.body_mut().read_to_string().unwrap_or_default();
            let status = response.status().as_u16();
            bail!("Failed to pull model: {status} {why}");
        }
        let body = response.body_mut().with_config().limit(u64::MAX).reader();
        for line in BufReader::new(body).split(b'\n') {
            let Ok(said) = serde_json::from_slice::<Value>(&line?) else {
                continue;
            };
            // It has begun by then, so this is how it says it failed.
            if let Some(why) = said["error"].as_str() {
                bail!("Failed to pull model: {why}");
            }
            progress(Pull {
                status: said["status"].as_str().unwrap_or_default().into(),
                total: said["total"].as_u64().unwrap_or(0),
                completed: said["completed"].as_u64().unwrap_or(0),
            });
        }
        Ok(())
    }

    /// Lets the vision model go from memory.
    pub fn unload(&self) {
        if let Err(e) = self.post(
            "/api/generate",
            &json!({ "model": VISION_MODEL, "keep_alive": 0 }),
        ) {
            log::info!("couldn't unload the model: {e}");
        }
    }

    /// The vector for something being looked for. The model is trained with these prefixes, and
    /// does noticeably worse without.
    pub fn embed_query(&self, text: &str) -> Option<Vec<f64>> {
        self.embed("search_query: ", text)
    }

    /// The vector for something to be found.
    pub fn embed_document(&self, text: &str) -> Option<Vec<f64>> {
        self.embed("search_document: ", text)
    }

    fn embed(&self, prefix: &str, text: &str) -> Option<Vec<f64>> {
        if text.is_empty() {
            return None;
        }
        let body = json!({ "model": EMBED_MODEL, "prompt": format!("{prefix}{text}") });
        match self.post("/api/embeddings", &body) {
            Ok(reply) => {
                let vector: Option<Vec<f64>> = reply["embedding"]
                    .as_array()?
                    .iter()
                    .map(Value::as_f64)
                    .collect();
                vector.filter(|v| !v.is_empty())
            }
            Err(e) => {
                log::warn!("couldn't embed: {e}");
                None
            }
        }
    }

    pub fn describe_picture(&self, picture: &Path) -> Result<Description> {
        let body = json!({
            "model": VISION_MODEL,
            "prompt": include_str!("describe-picture.txt"),
            "images": [for_model(Source::File(picture), PICTURE_SIZE)?],
            "stream": false,
            "options": { "temperature": 0.3, "num_ctx": 4096 },
        });
        Ok(captions::description(&self.generate(&body)?))
    }

    pub fn describe_video(
        &self,
        sheet: &ContactSheet,
        duration_ms: Option<i64>,
    ) -> Result<Description> {
        let length = media::duration_text(duration_ms)
            .map_or(String::new(), |length| format!(" The clip runs {length}."));
        let prompt = include_str!("describe-video.txt")
            .replace("{frames}", &sheet.times.len().to_string())
            .replace("{length}", &length);
        let body = json!({
            "model": VISION_MODEL,
            "prompt": prompt,
            "images": [for_model(Source::Bytes(&sheet.png), SHEET_SIZE)?],
            "stream": false,
            "options": { "temperature": 0.3, "num_ctx": 4096 },
        });
        Ok(captions::description(&self.generate(&body)?))
    }

    /// Captions pictures fitting a brief might have. Being in the same style as real captions,
    /// they find them better than the brief does. None if it fails.
    pub fn imagine_captions(&self, brief: &str, count: usize) -> Vec<String> {
        let prompt = include_str!("imagine-captions.txt")
            .replace("{count}", &count.to_string())
            .replace("{brief}", brief);
        let body = json!({
            "model": VISION_MODEL,
            "prompt": prompt,
            "stream": false,
            "options": { "temperature": 0.7, "num_predict": 260 },
        });
        match self.generate(&body) {
            Ok(reply) => captions::list(&reply, count),
            Err(e) => {
                log::warn!("couldn't imagine captions: {e}");
                Vec::new()
            }
        }
    }

    pub fn read_brief(&self, brief: &str) -> Option<Brief> {
        // The order matters: it's the order the model answers in.
        let texts = || json!({ "type": "array", "items": { "type": "string" } });
        let mut themes = texts();
        themes["maxItems"] = 3.into();
        let body = json!({
            "model": VISION_MODEL,
            "prompt": include_str!("read-brief.txt").replace("{brief}", brief),
            "stream": false,
            "format": {
                "type": "object",
                "properties": {
                    "facets": themes,
                    "exclusions": texts(),
                    "colors": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": { "name": { "type": "string" }, "hex": { "type": "string" } },
                            "required": ["name", "hex"],
                        },
                    },
                    "monochrome": { "type": "boolean" },
                },
                "required": ["facets", "exclusions", "colors", "monochrome"],
            },
            "options": { "temperature": 0.2, "num_predict": 300 },
        });
        let reply = self
            .generate(&body)
            .and_then(|reply| Ok(serde_json::from_str::<Value>(&reply)?))
            .map_err(|e| log::warn!("couldn't read the brief: {e}"))
            .ok()?;
        parse_brief(&reply, brief)
    }

    /// How well a picture fits a brief, 0 to 10.
    pub fn judge(&self, picture: &Path, brief: &str, exclusions: &[String]) -> Option<i64> {
        let judge = || -> Result<Option<i64>> {
            let excluded = if exclusions.is_empty() {
                String::new()
            } else {
                format!("\nMust NOT contain: {}", exclusions.join(", "))
            };
            let prompt = include_str!("judge-picture.txt")
                .replace("{excluded}", &excluded)
                .replace("{brief}", brief);
            let body = json!({
                "model": VISION_MODEL,
                "prompt": prompt,
                "images": [for_model(Source::File(picture), PICTURE_SIZE)?],
                "stream": false,
                "format": {
                    "type": "object",
                    "properties": {
                        "score": { "type": "integer", "minimum": 0, "maximum": 10 },
                        "reason": { "type": "string", "maxLength": 120 },
                    },
                    "required": ["score", "reason"],
                },
                "options": { "temperature": 0.1, "num_predict": 220 },
            });
            let reply = self.generate(&body)?;
            let score = match serde_json::from_str::<Value>(&reply) {
                Ok(reply) => reply["score"].as_f64(),
                // Cut off part way through its reason. The score comes first.
                Err(_) => Regex::new(r#""score"\s*:\s*([0-9]+)"#)?
                    .captures(&reply)
                    .and_then(|c| c[1].parse().ok()),
            };
            Ok(score.map(|s| (s + 0.5).floor().clamp(0.0, 10.0) as i64))
        };
        judge().unwrap_or_else(|e| {
            log::warn!("couldn't judge a picture: {e}");
            None
        })
    }
}

fn parse_brief(reply: &Value, brief: &str) -> Option<Brief> {
    let none = Vec::new();
    reply.as_object()?;
    let list = |key: &str| match &reply[key] {
        Value::Null => Some(&none),
        Value::Array(items) => Some(items),
        _ => None,
    };
    let text = |v: &Value| {
        v.as_str()
            .map_or_else(|| v.to_string(), str::to_owned)
            .trim()
            .to_owned()
    };
    let negated = |t: &str| {
        let t = t.to_lowercase();
        ["no", "without"].iter().any(|no| {
            t.strip_prefix(no)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
    };
    let mut themes: Vec<String> = list("facets")?
        .iter()
        .map(text)
        .filter(|t| t.encode_utf16().count() >= 3 && !negated(t))
        .take(3)
        .collect();
    if themes.is_empty() {
        themes.push(brief.into());
    }
    let is_hex = |hex: &str| {
        let digits = hex.trim();
        let digits = digits.strip_prefix('#').unwrap_or(digits);
        digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
    };
    Some(Brief {
        themes,
        exclusions: list("exclusions")?
            .iter()
            .map(|e| text(e).to_lowercase())
            .filter(|e| e.encode_utf16().count() >= 2)
            .collect(),
        colors: list("colors")?
            .iter()
            .filter_map(|c| Some((text(&c["name"]), c["hex"].as_str()?.to_owned())))
            .filter(|(_, hex)| is_hex(hex))
            .collect(),
        monochrome: reply["monochrome"].as_bool().unwrap_or(false),
    })
}

/// A PNG no larger than `size`, in base64.
fn for_model(source: Source, size: i32) -> Result<String> {
    let resize = Resize {
        width: size,
        height: size,
        fit: Fit::Inside,
        only_shrink: true,
    };
    let png = pictures::png(
        source,
        Steps {
            resize: Some(resize),
            ..Default::default()
        },
    )?;
    Ok(to_base64(&png))
}

fn to_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let held =
            group.iter().fold(0u32, |held, b| held << 8 | u32::from(*b)) << (8 * (3 - group.len()));
        for n in 0..4 {
            let digit = DIGITS[(held >> (18 - 6 * n)) as usize & 63];
            text.push(if n <= group.len() { digit as char } else { '=' });
        }
    }
    text
}
