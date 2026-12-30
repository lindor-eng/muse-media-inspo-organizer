//! Does a list of things to a library through the Rust core and prints what each gave back, for
//! `parity/library.mjs` to compare with 1.6.0.
//!
//! Usage: library <user data folder> < operations.json
//! Operations are `[name, argument...]`, named and shaped as 1.6.0's window asked for them. A string
//! `"$n"` or `"$n.key.key"` is what operation n gave back, and `"@/name"` is in the user data folder.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use muse_core::ai::ollama::Ollama;
use muse_core::ai::search::{self, BoardStage, Match, NoneSimilar};
use muse_core::ai::{embeddings, tagging};
use muse_core::bundle::{self, Incoming, Side, Step};
use muse_core::db::{folders, images, similarity, tags};
use muse_core::import::{Imported, Importer, Outcome, Progress, Totals};
use muse_core::preferences::UpdateCheck;
use muse_core::sync::changes;
use muse_core::sync::protocol::{Reference, Row};
use muse_core::updates::Update;
use muse_core::{Event, Muse, Setup, Work, drag, extension, media, palette, sync, updates, video};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};

type Events = Arc<Mutex<Vec<Value>>>;

struct Rust {
    muse: Muse,
    db: Connection,
    events: Events,
    incoming: Option<Incoming>,
}

fn event_json(event: Event) -> Value {
    let work = |name,
                Work {
                    done,
                    total,
                    status,
                }| json!([name, done, total, status]);
    match event {
        Event::Import(progress) => json!(["import", progress.to_string()]),
        Event::Bundle(path) => json!(["bundle", path]),
        Event::Tagging(w) => work("tagging", w),
        Event::Indexing(w) => work("indexing", w),
        Event::LibraryChanged => json!(["changed"]),
        Event::Update(update) => json!(["update", update_json(&update)]),
        Event::Sync(state) => json!(["sync", state]),
        Event::Synced(summary) => json!(["synced", summary]),
    }
}

fn update_json(update: &Update) -> Value {
    json!({
        "version": update.version,
        "notes": update.notes,
        "pkgUrl": update.address,
        "size": update.size,
        "filename": update.filename,
    })
}

fn summary(summary: &muse_core::import::Summary) -> Value {
    let totals = summary.totals;
    json!({
        "results": summary.results.iter().map(imported).collect::<Vec<_>>(),
        "bundles": summary.bundles,
        "emptySources": totals.empty,
        "imported": totals.imported,
        "duplicates": totals.duplicates,
        "failed": totals.failed,
        "foldersCreated": totals.boards,
    })
}

fn side(side: &Side) -> Value {
    let picture = side
        .thumbnail
        .as_ref()
        .and_then(|p| Some(sha256(&std::fs::read(p).ok()?)));
    json!([side.title, side.board, side.tags, side.is_trashed, picture])
}

fn dated(seconds: f64) -> Value {
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs_f64();
    if seconds > now - 5.0 {
        json!("just now")
    } else {
        json!((seconds * 1000.0).round())
    }
}

fn scratch() -> usize {
    let entries = std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten();
    let ours = |name: &str| name.starts_with("muse-import-") || name.starts_with("muse-export-");
    entries
        .filter(|e| ours(&e.file_name().to_string_lossy()))
        .count()
}

/// What the core would log goes to stderr.
struct Log;

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        eprintln!("{}: {}", record.level(), record.args());
    }
    fn flush(&self) {}
}

fn main() -> Result<()> {
    log::set_logger(&Log).expect("the only logger");
    log::set_max_level(log::LevelFilter::Warn);
    let user_data = std::env::args().nth(1).context("which folder?")?;
    let user_data = Path::new(&user_data);
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let operations: Vec<Vec<Value>> = serde_json::from_str(&input)?;

    let events: Events = Arc::default();
    let heard = events.clone();
    let hear = move |event| {
        // Asked for with `sync:state`.
        if !matches!(event, Event::Sync(_)) {
            heard.lock().expect("no one panics").push(event_json(event));
        }
    };
    let muse = Muse::open(setup(user_data), Arc::new(hear))?;
    let mut side = Rust {
        db: muse.connect()?,
        muse,
        events,
        incoming: None,
    };
    let mut results: Vec<Value> = Vec::new();
    for operation in operations {
        let filled: Vec<Value> = operation
            .iter()
            .map(|v| fill(v, &results, user_data))
            .collect();
        let name = filled[0].as_str().context("an operation has no name")?;
        let result = side.run(name, &filled[1..]);
        results.push(result.unwrap_or_else(|e| json!({ "threw": format!("{name}: {e}") })));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}

fn fill(value: &Value, results: &[Value], user_data: &Path) -> Value {
    match value {
        Value::String(s) if s.starts_with("@/") => json!(user_data.join(&s[2..])),
        Value::String(s) if s.starts_with('$') => {
            let (n, path) = s[1..].split_once('.').unwrap_or((&s[1..], ""));
            let result = &results[n.parse::<usize>().expect("an operation's number")];
            let pointer = path
                .split('.')
                .filter(|k| !k.is_empty())
                .map(|k| format!("/{k}"));
            result
                .pointer(&pointer.collect::<String>())
                .cloned()
                .unwrap_or_default()
        }
        Value::Array(items) => items.iter().map(|v| fill(v, results, user_data)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(k, v)| (k.clone(), fill(v, results, user_data)))
            .collect(),
        other => other.clone(),
    }
}

fn give(value: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(value)?)
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

/// Left out is "leave it"; null is "clear it".
fn clearable(from: &Value, key: &str) -> Option<Option<String>> {
    from.get(key).map(|v| text(Some(v)))
}

/// As 1.6.0 reported it.
fn imported(result: &Imported) -> Value {
    let mut out = json!({
        "id": result.id,
        "filename": result.filename,
        "thumbnail_path": result.thumbnail.clone().unwrap_or_default(),
        "success": result.succeeded(),
    });
    match &result.outcome {
        Outcome::Added => {}
        Outcome::Restored => out["restored"] = true.into(),
        Outcome::Duplicate => out["duplicate"] = true.into(),
        Outcome::Failed(why) => out["error"] = why.clone().into(),
    }
    out
}

fn found(matches: &[Match]) -> Value {
    matches
        .iter()
        .map(|m| json!({ "image_id": m.id, "distance": 1.0 - m.cosine }))
        .collect()
}

/// An address nothing answers at, unless told otherwise.
fn address(variable: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| "http://127.0.0.1:1".into())
}

fn ollama() -> Ollama {
    Ollama::new(address("MUSE_OLLAMA"))
}

/// Nothing of the real Muse's: not its port, nor the engine or extension it comes with.
fn setup(user_data: &Path) -> Setup {
    let resources = std::env::var_os("MUSE_RESOURCES").unwrap_or_else(|| "/nowhere".into());
    let packaged = std::env::var_os("MUSE_PACKAGED").is_some();
    Setup {
        ollama: address("MUSE_OLLAMA"),
        releases: address("MUSE_RELEASES"),
        capture_port: std::env::var("MUSE_PORT").map_or(0, |port| port.parse().unwrap_or(0)),
        ..Setup::new(user_data.into(), resources.into(), packaged)
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn colors(db: &Connection, image: &str) -> Result<Value> {
    let rows: Vec<_> = images::colors(db, image)?
        .iter()
        .map(|c| json!({ "hex_color": c.hex, "percentage": c.percentage }))
        .collect();
    give(rows)
}

impl Rust {
    fn run(&mut self, name: &str, args: &[Value]) -> Result<Value> {
        let Self {
            muse,
            db,
            events,
            incoming,
        } = self;
        let db: &Connection = db;
        let library = muse.library();
        let none = Value::Null;
        let first = args.first().unwrap_or(&none);
        let second = args.get(1).unwrap_or(&none);
        let id = first.as_str().unwrap_or_default();
        match name {
            "folders:getAll" => give(folders::all(db)?),
            "folders:create" => give(folders::create(db, id, second.as_str())?),
            "folders:update" => {
                let changes = folders::Changes {
                    name: text(second.get("name")),
                    parent_id: clearable(second, "parent_id"),
                    sort_order: second.get("sort_order").and_then(Value::as_i64),
                    color: clearable(second, "color"),
                };
                give(folders::update(db, id, changes)?)
            }
            "folders:delete" => give(folders::delete(db, id)?),

            "images:query" => {
                let filter = images::Filter {
                    trashed: first["is_trashed"].as_bool().unwrap_or(false),
                    folder_id: clearable(first, "folder_id"),
                    file_type: text(first.get("file_type")),
                    tag_ids: serde_json::from_value(first["tag_ids"].clone()).unwrap_or_default(),
                    untagged: first["untagged"].as_bool().unwrap_or(false),
                };
                let limit = match second.as_i64() {
                    None => Some(100),
                    Some(n) => u32::try_from(n).ok().filter(|&n| n > 0),
                };
                let offset = args.get(2).and_then(Value::as_u64).unwrap_or(0) as u32;
                let (images, total) = images::query(db, &filter, limit, offset)?;
                Ok(json!({ "images": images, "total": total }))
            }
            "images:getById" => give(images::get(db, id)?),
            "images:update" => {
                let changes = images::Changes {
                    title: text(second.get("title")),
                    notes: text(second.get("notes")),
                    alt_text: text(second.get("alt_text")),
                    source_url: text(second.get("source_url")),
                    folder_id: clearable(second, "folder_id"),
                };
                give(images::update(db, id, changes)?)
            }
            "images:trash" => give(images::trash(db, id)?),
            "images:restore" => give(images::restore(db, id)?),
            "images:delete" => give(images::delete(db, id)?),
            "images:restoreAll" => give(images::restore_all(db)?),
            "images:emptyTrash" => give(images::empty_trash(db)?),
            "images:getCounts" => give(images::counts(db)?),

            "tags:getAll" => give(tags::all(db)?),
            "tags:create" => give(tags::create(db, id, second.as_str())?),
            "tags:delete" => give(tags::delete(db, id)?),
            "tags:addToImage" => give(tags::add_to_image(
                db,
                id,
                second.as_str().unwrap_or_default(),
                false,
                None,
            )?),
            "tags:removeFromImage" => give(tags::remove_from_image(
                db,
                id,
                second.as_str().unwrap_or_default(),
            )?),
            "tags:getForImage" => give(tags::for_image(db, id)?),
            "colors:getForImage" => colors(db, id),

            "similarity:load" => give(similarity::load(db)?.to_json()),
            "similarity:save" => {
                let floor = first.get("similarityFloor").map(|v| match v.as_str() {
                    Some("broad") => Some(similarity::Likeness::Broad),
                    Some("balanced") => Some(similarity::Likeness::Balanced),
                    Some("strict") => Some(similarity::Likeness::Strict),
                    _ => None,
                });
                let max_results = first.get("maxResults").and_then(Value::as_i64);
                give(similarity::save(db, similarity::Changes { floor, max_results })?.to_json())
            }

            "preferences:get" => give(muse.preferences()),
            "preferences:set" => {
                let changed = muse.change_preferences(|p| {
                    let on = |key: &str| first.get(key).and_then(Value::as_bool);
                    p.check_updates_on_launch =
                        on("checkUpdatesOnLaunch").unwrap_or(p.check_updates_on_launch);
                    p.describe_imports = on("describeImports").unwrap_or(p.describe_imports);
                    p.accept_captures = on("acceptCaptures").unwrap_or(p.accept_captures);
                    if let Some(days) = first.get("emptyTrashAfterDays").and_then(Value::as_u64) {
                        p.empty_trash_after_days = days as u32;
                    }
                    if let Some(board) = clearable(first, "captureFolderId") {
                        p.capture_folder_id = board;
                    }
                    if let Some(check) = first.get("lastUpdateCheck") {
                        p.last_update_check = Some(UpdateCheck {
                            at: check["at"].as_i64().unwrap_or(0),
                            up_to_date: check["upToDate"].as_bool().unwrap_or(false),
                            latest_version: text(check.get("latestVersion")),
                            error: text(check.get("error")),
                        });
                    }
                });
                give(changed)
            }

            "import" => {
                let paths: Vec<PathBuf> = serde_json::from_value(first.clone())?;
                let mut stages = Vec::new();
                let mut say = |p: Progress| stages.push(p.to_string());
                let summary = Importer { db, library }.files(&paths, second.as_str(), &mut say)?;
                say(Progress::Done(summary.totals));
                let mut out = self::summary(&summary);
                out["stages"] = stages.into();
                Ok(out)
            }
            "import:address" => Ok(imported(
                &Importer { db, library }.address(id, second.as_str()),
            )),
            "import:bytes" => {
                let bytes = muse_core::base64::decode(id);
                let board = args.get(2).and_then(Value::as_str);
                let result = Importer { db, library }.bytes(
                    &bytes,
                    second.as_str().unwrap_or_default(),
                    board,
                )?;
                Ok(imported(&result))
            }
            "ai:describe" => {
                tagging::describe(db, &ollama(), id, second.as_bool().unwrap_or(false));
                Ok(Value::Null)
            }
            "ai:index" => give(search::index(
                db,
                &ollama(),
                id,
                Path::new(second.as_str().unwrap_or_default()),
            )?),
            "ai:search" => {
                let limit = second.as_u64().unwrap_or(20) as usize;
                Ok(found(&search::by_text(
                    db,
                    &ollama(),
                    id,
                    limit,
                    args[2].as_bool() == Some(true),
                )?))
            }
            "ai:moodboard" => {
                let mut stages = Vec::new();
                let look = args[2].as_bool() == Some(true);
                let limit = second.as_u64().unwrap_or(24) as usize;
                let board = search::moodboard(db, &ollama(), id, limit, look, |stage| {
                    stages.push(match stage {
                        BoardStage::Analyzing => json!(["analyzing", null, null]),
                        BoardStage::Searching => json!(["searching", null, null]),
                        BoardStage::Verifying { current, total } => {
                            json!(["verifying", current, total])
                        }
                    });
                })?;
                Ok(json!({ "found": found(&board), "stages": stages }))
            }
            "ai:similar" => {
                let similar = search::similar(db, &ollama(), id, second.as_bool() == Some(true))?;
                let hint = similar.none.map(|none| match none {
                    NoneSimilar::OllamaUnavailable => "ollama_unavailable",
                    NoneSimilar::EmbeddingFailed => "embedding_failed",
                    NoneSimilar::NothingToCompare => "needs_other_indexed_images",
                    NoneSimilar::BelowThreshold => "similarity_below_threshold",
                });
                let meta = similar.about.map(|a| {
                    json!([
                        a.had_embedding,
                        a.others,
                        a.prefs.floor,
                        a.prefs.min_cosine(),
                        a.prefs.max_results,
                        a.by_color
                    ])
                });
                let matches: Vec<_> = similar
                    .matches
                    .iter()
                    .map(|(i, s)| json!([i.id, s]))
                    .collect();
                Ok(json!({ "matches": matches, "hint": hint, "meta": meta }))
            }
            "ai:upgrade" => {
                let mut last = Value::Null;
                let done = embeddings::upgrade(db, &ollama(), |n, total| last = json!([n, total]))?;
                Ok(json!({ "done": done, "last": last }))
            }
            "ai:outdated" => give(tagging::outdated(db)?),
            "app:import" => {
                let paths: Vec<PathBuf> = serde_json::from_value(first.clone())?;
                Ok(summary(&muse.import(&paths, second.as_str())?))
            }
            "app:address" => Ok(imported(&muse.import_address(id, second.as_str())?)),
            "app:bytes" | "app:captured" => {
                let bytes = muse_core::base64::decode(id);
                let filename = second.as_str().unwrap_or_default();
                let board = args.get(2).and_then(Value::as_str);
                Ok(imported(&if name == "app:bytes" {
                    muse.import_bytes(&bytes, filename, board)?
                } else {
                    muse.import_captured(&bytes, filename)?
                }))
            }
            "app:reanalyze" => {
                let ids: Vec<String> = serde_json::from_value(first.clone())?;
                // An error is that they were done before it could wait.
                let _ = muse.reanalyze(&ids).recv();
                Ok(Value::Null)
            }
            "app:reanalyzeAll" => give(muse.reanalyze_all()?),
            "app:upgradeCaptions" => give(muse.upgrade_captions()?),
            "app:palettes" => give(muse.fill_in_palettes()?),
            "app:start" => {
                muse.start();
                Ok(Value::Null)
            }
            "app:upgradeIndex" => give(muse.upgrade_index()?),
            "app:sweep" => give(muse.sweep_trash()?),
            "app:wait" => {
                while muse.queue().is_running() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(Value::Null)
            }
            "app:events" => give(std::mem::take(&mut *events.lock().expect("no one panics"))),
            "app:stop" => {
                muse.stop();
                Ok(Value::Null)
            }
            "app:listening" => give(muse.is_listening_for_captures()),
            "app:libraryInfo" => {
                let info = muse.library_info()?;
                // Its size depends on when it was last tidied.
                let database: u64 = ["library.db", "library.db-wal", "library.db-shm"]
                    .iter()
                    .filter_map(|name| Some(std::fs::metadata(library.join(name)).ok()?.len()))
                    .sum();
                Ok(
                    json!({ "items": info.items, "trashed": info.trashed, "bytes": info.bytes - database }),
                )
            }
            "app:checkForUpdate" => {
                let found = muse.check_for_update();
                Ok(json!({
                    "update": found.iter().flatten().next().map(update_json),
                    "error": found.as_ref().err().map(ToString::to_string),
                }))
            }
            "update:isNewer" => give(updates::is_newer(id, second.as_str().unwrap_or_default())),
            "update:summarize" => {
                let found = muse_core::release_notes::summarize(id);
                Ok(json!({ "warning": found.warning, "items": found.items, "more": found.more }))
            }
            "update:download" => {
                let mut said = Vec::new();
                let update = Update {
                    version: String::new(),
                    notes: String::new(),
                    address: text(first.get("pkgUrl")).unwrap_or_default(),
                    size: first["size"].as_u64().unwrap_or(0),
                    filename: text(first.get("filename")).unwrap_or_default(),
                };
                let path =
                    updates::download(&update, |done, total| said.push(json!([done, total])))?;
                Ok(json!({
                    "name": path.file_name().map(|n| n.to_string_lossy()),
                    "hash": sha256(&std::fs::read(&path)?),
                    "last": said.last(),
                }))
            }
            "engine:start" => Ok(match muse.start_engine() {
                Ok(()) => json!({ "running": true }),
                Err(failure) => json!({
                    "running": false,
                    "message": failure.reason.to_string(),
                    "detail": failure.detail,
                }),
            }),
            "engine:status" => {
                let status = muse.ai_status();
                Ok(json!([
                    status.running,
                    status.has_vision_model,
                    status.has_embed_model
                ]))
            }
            "engine:hasModel" => give(muse.ollama().has_model(id)),
            "engine:pull" => {
                let mut said = Vec::new();
                let pulled = muse
                    .ollama()
                    .pull(id, |p| said.push(json!([p.status, p.total, p.completed])));
                Ok(json!({ "said": said, "error": pulled.err().map(|e| e.to_string()) }))
            }
            "extension:install" => give(muse.install_extension()),
            "extension:id" => give(extension::id(&setup(library).resources)),

            "test:until" => {
                while !Path::new(id).exists() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(Value::Null)
            }
            "test:pause" => {
                let ms = first.as_u64().unwrap_or(0);
                std::thread::sleep(std::time::Duration::from_millis(ms));
                Ok(Value::Null)
            }
            "test:sql" => give(db.execute_batch(id)?),

            "drag" => {
                let ids: Vec<String> = serde_json::from_value(first.clone())?;
                let mut images = Vec::new();
                for id in ids {
                    images.extend(images::get(db, &id)?);
                }
                let files = muse.staging().copies(&images)?;
                let Some(front) = images.iter().find(|i| Path::new(&i.original_path).exists())
                else {
                    return Ok(Value::Null);
                };
                let mut about = Vec::new();
                for file in &files {
                    let modified = file
                        .metadata()?
                        .modified()?
                        .duration_since(std::time::UNIX_EPOCH);
                    let modified =
                        modified.map_or_else(|e| -e.duration().as_secs_f64(), |d| d.as_secs_f64());
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    about.push(json!([
                        name,
                        sha256(&std::fs::read(file)?),
                        dated(modified)
                    ]));
                }
                Ok(
                    json!({ "files": files, "picture": sha256(&drag::picture(front)), "about": about }),
                )
            }
            "drag:holds" => give(muse.staging().holds(Path::new(id))),
            "drag:clear" => {
                muse.staging().clear();
                Ok(Value::Null)
            }

            "bundle:export" => {
                let mut steps: Vec<Step> = Vec::new();
                let done = bundle::export(db, library, Path::new(id), |step| steps.push(step))?;
                let whole = done.bytes == std::fs::metadata(id)?.len();
                Ok(json!({
                    "originals": done.originals, "thumbnails": done.thumbnails, "whole": whole,
                    "steps": steps, "scratch": scratch(),
                }))
            }
            "bundle:inspect" => {
                let mut steps: Vec<Step> = Vec::new();
                let found = bundle::inspect(db, Path::new(id), |step| steps.push(step))?;
                let duplicates: Vec<_> = found
                    .duplicates
                    .iter()
                    .map(|d| {
                        json!({
                            "hash": d.hash, "filename": d.filename, "localId": d.local_id,
                            "incoming": side(&d.incoming), "local": side(&d.local),
                        })
                    })
                    .collect();
                let (total, new) = (found.total, found.new);
                *incoming = Some(found);
                Ok(json!({ "total": total, "new": new, "steps": steps, "duplicates": duplicates }))
            }
            "bundle:apply" => {
                let mut steps: Vec<Step> = Vec::new();
                let replace = serde_json::from_value(first.clone())?;
                let incoming = incoming.take().context("nothing's been opened")?;
                let done = incoming.apply(db, library, &replace, |step| steps.push(step))?;
                Ok(json!({
                    "added": done.added, "replaced": done.replaced, "kept": done.kept,
                    "steps": steps,
                }))
            }
            "bundle:cancel" => {
                *incoming = None;
                give(scratch())
            }
            "status" => {
                let n = |key: &str| first[key].as_u64().unwrap_or(0) as usize;
                let progress = match first["phase"].as_str() {
                    Some("scan") => Progress::Scanning,
                    Some("import") => Progress::Importing {
                        done: n("current"),
                        total: n("total"),
                    },
                    _ => Progress::Done(Totals {
                        imported: n("imported"),
                        duplicates: n("duplicates"),
                        failed: n("failed"),
                        boards: n("foldersCreated"),
                        empty: n("emptySources"),
                    }),
                };
                give(progress.to_string())
            }
            "duration" => give(media::duration_text(first.as_i64())),
            "video:length" => give(video::duration(Path::new(id))),
            "video:sheet" => {
                let sheet = video::contact_sheet(Path::new(id), second.as_i64())?;
                Ok(
                    json!({ "png": sha256(&sheet.png), "bytes": sheet.png.len(), "times": sheet.times }),
                )
            }

            // Not things 1.6.0's window could ask for, but what its importer and startup do.
            "test:colors" => {
                let path = second.as_str().unwrap_or_default();
                palette::store(db, id, Path::new(path))?;
                colors(db, id)
            }
            "test:withoutPalettes" => give(
                images::without_palettes(db)?
                    .iter()
                    .map(|r| &r.0)
                    .collect::<Vec<_>>(),
            ),
            "sync:state" => give(muse.sync().context("not started")?.state()),
            "sync:setName" => {
                muse.sync().context("not started")?.set_name(id);
                Ok(Value::Null)
            }
            "sync:read" => {
                let limit = second.as_u64().unwrap_or(0) as usize;
                give(changes::read(db, first.as_i64().unwrap_or(0), limit)?)
            }
            "sync:pending" => give(changes::pending(db, first.as_i64().unwrap_or(0))?),
            "sync:rows" => {
                let wanted: Vec<Reference> = serde_json::from_value(first.clone())?;
                give(changes::read_rows(db, &wanted)?)
            }
            "sync:missing" => {
                let rows: Vec<Row> = serde_json::from_value(first.clone())?;
                let files: Vec<_> = changes::missing_files(library, &rows)
                    .into_iter()
                    .map(|f| json!([f.kind.folder(), f.name, f.hash]))
                    .collect();
                Ok(
                    json!({ "rows": changes::missing(db, &rows)?, "files": files,
                    "wanted": changes::wanted(db, rows)?.len() }),
                )
            }
            "sync:apply" => {
                let rows: Vec<Row> = serde_json::from_value(first.clone())?;
                let done = changes::apply(db, library, rows)?;
                Ok(json!([
                    done.applied,
                    done.added,
                    done.removed,
                    done.changed
                ]))
            }
            "test:claimDevice" => give(sync::schema::claim_device(db, id)?),
            "test:markChanged" => give(sync::schema::mark_image_changed(db, id)?),
            _ => bail!("the Rust side doesn't do this yet"),
        }
    }
}
