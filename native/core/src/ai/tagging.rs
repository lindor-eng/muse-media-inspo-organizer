//! Having the model describe and tag what's in the library.

use std::path::Path;

use anyhow::Result;
use rusqlite::Connection;

use super::ollama::Ollama;
use crate::db::{images, tags};
use crate::{media, video};

/// Goes up with a new model or prompt; anything described before is then described again.
pub const CAPTIONS_VERSION: i64 = 2;
/// 1.6.0 gives every tag the model chose this confidence.
const CONFIDENCE: f64 = 0.8;

/// Describes and tags a picture or video. With `refresh`, that replaces the model's earlier notes
/// and tags; tags people added stay. Failing leaves it as it was, and is only logged.
pub fn describe(db: &Connection, ollama: &Ollama, id: &str, refresh: bool) {
    if !ollama.is_running() {
        return log::warn!("Ollama isn't running, so {id} isn't described");
    }
    if let Err(e) = try_describe(db, ollama, id, refresh) {
        log::error!("couldn't describe {id}: {e:#}");
    }
}

fn try_describe(db: &Connection, ollama: &Ollama, id: &str, refresh: bool) -> Result<()> {
    let Some(image) = images::get(db, id)? else {
        return Ok(());
    };
    let described = if media::is_video(image.file_type.as_deref().unwrap_or_default()) {
        if !video::is_available() {
            log::warn!("there's no ffmpeg, so {id} isn't described");
            return Ok(());
        }
        // From the video itself: the thumbnail is one frame of it.
        let sheet = video::contact_sheet(Path::new(&image.original_path), image.duration_ms)?;
        ollama.describe_video(&sheet, image.duration_ms)?
    } else {
        let thumbnail = image
            .thumbnail_path
            .as_ref()
            .filter(|path| !path.is_empty());
        ollama.describe_picture(Path::new(thumbnail.unwrap_or(&image.original_path)))?
    };

    let change = |changes| images::update(db, id, changes);
    if !described.alt_text.is_empty() {
        change(images::Changes {
            alt_text: Some(described.alt_text),
            ..Default::default()
        })?;
    }
    if !described.notes.is_empty() && (image.notes.is_empty() || refresh) {
        change(images::Changes {
            notes: Some(described.notes),
            ..Default::default()
        })?;
    }
    if refresh {
        db.execute(
            "DELETE FROM image_tags WHERE image_id = ? AND is_auto = 1",
            [id],
        )?;
    }
    for name in &described.tags {
        let tag = tags::create(db, name, None)?;
        tags::add_to_image(db, id, &tag.id, true, Some(CONFIDENCE))?;
    }
    images::set_captions_version(db, id, CAPTIONS_VERSION)?;
    Ok(())
}

/// What an older model or prompt described, or none did. Not what came by sync: the computer it
/// came from describes that, and sync brings the result.
pub fn outdated(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare(
        "SELECT id FROM images WHERE is_trashed = 0 AND COALESCE(captions_version, 1) < ?
         AND id NOT IN (SELECT image_id FROM sync_received)",
    )?
    .query_map([CAPTIONS_VERSION], |row| row.get(0))?
    .collect()
}
