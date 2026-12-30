//! Does a list of things to a library through the Rust core and prints what each gave back, for
//! `parity/library.mjs` to compare with 1.6.0.
//!
//! Usage: library <user data folder> < operations.json
//! Operations are `[name, argument...]`, named and shaped as 1.6.0's window asked for them. A string
//! `"$n"` or `"$n.key.key"` is what operation n gave back.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use muse_core::ai::ollama::Ollama;
use muse_core::ai::search::{self, BoardStage, Match, NoneSimilar};
use muse_core::ai::{embeddings, tagging};
use muse_core::db::{self, folders, images, similarity, tags};
use muse_core::import::{Imported, Importer, Outcome, Progress, Totals};
use muse_core::preferences::{PreferencesFile, UpdateCheck};
use muse_core::{media, palette, sync, video};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};

fn main() -> Result<()> {
    let user_data = std::env::args().nth(1).context("which folder?")?;
    let user_data = Path::new(&user_data);
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let operations: Vec<Vec<Value>> = serde_json::from_str(&input)?;

    let library = db::library_dir(user_data);
    let db = db::open(&library)?;
    let mut prefs = PreferencesFile::open(user_data);
    let mut results: Vec<Value> = Vec::new();
    for operation in operations {
        let filled: Vec<Value> = operation.iter().map(|v| fill(v, &results)).collect();
        let name = filled[0].as_str().context("an operation has no name")?;
        let result = run(&db, &library, &mut prefs, name, &filled[1..]);
        results.push(result.unwrap_or_else(|e| json!({ "threw": format!("{name}: {e}") })));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}

fn fill(value: &Value, results: &[Value]) -> Value {
    match value {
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
        Value::Array(items) => items.iter().map(|v| fill(v, results)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(k, v)| (k.clone(), fill(v, results)))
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

fn ollama() -> Ollama {
    Ollama::new(std::env::var("MUSE_OLLAMA").unwrap_or_else(|_| "http://127.0.0.1:1".into()))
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

fn run(
    db: &Connection,
    library: &Path,
    prefs: &mut PreferencesFile,
    name: &str,
    args: &[Value],
) -> Result<Value> {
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

        "preferences:get" => give(prefs.get()),
        "preferences:set" => {
            let changed = prefs.change(|p| {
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
            let totals = summary.totals;
            say(Progress::Done(totals));
            Ok(json!({
                "results": summary.results.iter().map(imported).collect::<Vec<_>>(),
                "bundles": summary.bundles,
                "emptySources": totals.empty,
                "imported": totals.imported,
                "duplicates": totals.duplicates,
                "failed": totals.failed,
                "foldersCreated": totals.boards,
                "stages": stages,
            }))
        }
        "import:address" => Ok(imported(
            &Importer { db, library }.address(id, second.as_str()),
        )),
        "import:bytes" => {
            let bytes = muse_core::import::base64(id);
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
            Ok(json!({ "png": sha256(&sheet.png), "bytes": sheet.png.len(), "times": sheet.times }))
        }

        // Not things 1.6.0's window could ask for, but what its importer and startup do.
        "test:colors" => {
            let path = second.as_str().unwrap_or_default();
            let source = muse_core::pictures::Source::File(Path::new(path));
            images::set_colors(db, id, &palette::extract(source))?;
            if let Some(index) = muse_core::color_index::compute(source) {
                images::set_color_index(db, id, &index)?;
            }
            colors(db, id)
        }
        "test:withoutPalettes" => give(
            images::without_palettes(db)?
                .iter()
                .map(|r| &r.0)
                .collect::<Vec<_>>(),
        ),
        "test:claimDevice" => give(sync::schema::claim_device(db, id)?),
        "test:markChanged" => give(sync::schema::mark_image_changed(db, id)?),
        _ => bail!("the Rust side doesn't do this yet"),
    }
}
