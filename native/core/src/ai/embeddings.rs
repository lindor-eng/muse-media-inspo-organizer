//! A vector for each picture, made from the words describing it.

use rusqlite::{Connection, OptionalExtension, params};

use super::ollama::Ollama;
use crate::db::{images, tags};
use crate::sync::schema::{mark_image_changed, setting};

const VERSION_KEY: &str = "embedding_index_version";
/// 2 has the model's prefixes on what it's given.
const VERSION: i64 = 2;

pub fn to_blob(vector: &[f64]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|v| (*v as f32).to_le_bytes())
        .collect()
}

pub fn from_blob(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

/// To length 1, so a dot product is a cosine.
pub fn normalized(vector: &[f64]) -> Vec<f64> {
    let length = vector.iter().fold(0.0, |sum, v| sum + v * v).sqrt();
    if !length.is_finite() || length == 0.0 {
        return vector.to_vec();
    }
    vector.iter().map(|v| v / length).collect()
}

pub fn store(db: &Connection, id: &str, vector: &[f64]) -> rusqlite::Result<()> {
    let work = crate::db::write(db)?;
    work.execute("DELETE FROM image_embeddings WHERE image_id = ?", [id])?;
    work.execute(
        "INSERT INTO image_embeddings (image_id, embedding) VALUES (?, ?)",
        params![id, to_blob(vector)],
    )?;
    mark_image_changed(&work, id)?;
    work.commit()
}

pub fn exists(db: &Connection, id: &str) -> rusqlite::Result<bool> {
    db.prepare_cached("SELECT 1 FROM image_embeddings WHERE image_id = ?")?
        .exists([id])
}

/// What a picture is found by: its alt text, notes and tags, or its filename if it has none.
fn words(image: &images::Image, tags: &[tags::ImageTag]) -> String {
    let mut parts: Vec<String> = [&image.alt_text, &image.notes]
        .into_iter()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    if !tags.is_empty() {
        let names: Vec<_> = tags.iter().map(|t| t.tag.name.as_str()).collect();
        parts.push(format!("Tags: {}", names.join(", ")));
    }
    if parts.is_empty() {
        parts.push(image.filename.clone());
    }
    parts.join("\n")
}

/// Makes a picture's vector from what's now said about it. False if it couldn't.
pub fn refresh(db: &Connection, ollama: &Ollama, id: &str) -> rusqlite::Result<bool> {
    let Some(image) = images::get(db, id)? else {
        return Ok(false);
    };
    let words = words(&image, &tags::for_image(db, id)?);
    if words.trim().is_empty() || !ollama.is_running() {
        return Ok(false);
    }
    let Some(vector) = ollama.embed_document(&words) else {
        return Ok(false);
    };
    store(db, id, &normalized(&vector))?;
    Ok(true)
}

/// Makes every vector again if they were made an older way. Unless all of them were, it tries
/// again next time. Gives how many were made and how many there are, or nothing if it wasn't needed
/// or Ollama isn't there.
pub fn upgrade(
    db: &Connection,
    ollama: &Ollama,
    mut progress: impl FnMut(usize, usize),
) -> rusqlite::Result<Option<(usize, usize)>> {
    let version = setting(db, VERSION_KEY)?.map_or(Some(1.0), |v| v.trim().parse::<f64>().ok());
    if version.is_some_and(|v| v >= VERSION as f64) {
        return Ok(None);
    }
    // Those in the Trash too: they may come back.
    let ids: Vec<String> = db
        .prepare(
            "SELECT e.image_id AS id FROM image_embeddings e INNER JOIN images i ON i.id = e.image_id",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if !ids.is_empty() && !ollama.is_running() {
        return Ok(None);
    }
    let mut made = 0;
    for (n, id) in ids.iter().enumerate() {
        made += usize::from(refresh(db, ollama, id).unwrap_or(false));
        progress(n + 1, ids.len());
    }
    if made == ids.len() {
        crate::sync::schema::set_setting(db, VERSION_KEY, &VERSION.to_string())?;
    }
    Ok(Some((made, ids.len())))
}

pub fn get(db: &Connection, id: &str) -> rusqlite::Result<Option<Vec<f32>>> {
    db.prepare_cached("SELECT embedding FROM image_embeddings WHERE image_id = ?")?
        .query_row([id], |row| Ok(from_blob(row.get_ref(0)?.as_blob()?)))
        .optional()
}
