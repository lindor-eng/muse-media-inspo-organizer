//! Finding pictures by words, choosing a moodboard, and finding pictures like another.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};

use super::embeddings::{self, normalized};
use super::ollama::Ollama;
use super::prompt_color::{ColorIntent, closeness, rgb};
use crate::color_index::{self, Hues};
use crate::db::images::{self, Image};
use crate::db::similarity::{self, SimilarityPrefs};
use crate::palette::{self, PaletteColor};
use crate::phash;
use crate::pictures::Source;

/// Below this, words have nothing to do with a picture.
const LEAST_COSINE: f64 = 0.62;
/// Nor does anything this far behind the best match belong with it.
const WINDOW: f64 = 0.1;

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub id: String,
    pub cosine: f64,
}

/// Best first. `only_good` leaves out weak matches rather than filling up to `limit`.
pub fn by_text(
    db: &Connection,
    ollama: &Ollama,
    query: &str,
    limit: usize,
    only_good: bool,
) -> Result<Vec<Match>> {
    if !ollama.is_running() {
        return Ok(Vec::new());
    }
    let Some(vector) = ollama.embed_query(query) else {
        return Ok(Vec::new());
    };
    let mut found = nearest(db, &to_f32(&normalized(&vector)), limit)?;
    if let Some(best) = found.first().filter(|_| only_good) {
        let floor = LEAST_COSINE.max(best.cosine - WINDOW);
        found.retain(|m| m.cosine >= floor);
    }
    Ok(found)
}

fn to_f32(vector: &[f64]) -> Vec<f32> {
    vector.iter().map(|v| *v as f32).collect()
}

fn blob(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// The dot product, which for these is the cosine. Not a number if they aren't as long.
fn dot(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() {
        return f64::NAN;
    }
    a.iter()
        .zip(b)
        .fold(0.0, |sum, (a, b)| sum + f64::from(*a) * f64::from(*b))
}

/// From -1 to 1, to 0 to 1.
fn likeness(cosine: f64) -> f64 {
    f64::midpoint(cosine, 1.0).clamp(0.0, 1.0)
}

/// sqlite-vec's nearest, as `(id, distance)`.
fn nearest_rows(
    db: &Connection,
    vector: &[f32],
    limit: usize,
) -> rusqlite::Result<Vec<(String, f64)>> {
    db.prepare_cached(
        "SELECT image_id, distance FROM image_embeddings WHERE embedding MATCH ? ORDER BY distance LIMIT ?",
    )?
    .query_map(params![blob(vector), limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

fn nearest(db: &Connection, vector: &[f32], limit: usize) -> rusqlite::Result<Vec<Match>> {
    let search = || -> rusqlite::Result<Vec<Match>> {
        // Those in the Trash take up places, so ask for that many more.
        let dead: i64 = db.query_row(
            "SELECT COUNT(*) AS c FROM image_embeddings e LEFT JOIN images i ON i.id = e.image_id
             WHERE i.id IS NULL OR i.is_trashed != 0",
            [],
            |row| row.get(0),
        )?;
        let mut found = Vec::new();
        for (id, distance) in nearest_rows(db, vector, limit + dead as usize)? {
            if images::get(db, &id)?.is_none_or(|image| image.is_trashed) {
                continue;
            }
            // Between vectors of length 1, distance squared is 2 - 2 × cosine.
            found.push(Match {
                id,
                cosine: 1.0 - distance * distance / 2.0,
            });
            if found.len() >= limit {
                break;
            }
        }
        Ok(found)
    };
    search().or_else(|e| {
        log::info!("comparing every vector, since the index couldn't: {e}");
        compare_all(db, vector, limit, "")
    })
}

fn compare_all(
    db: &Connection,
    vector: &[f32],
    limit: usize,
    except: &str,
) -> rusqlite::Result<Vec<Match>> {
    let mut found: Vec<Match> = db
        .prepare_cached(
            "SELECT e.image_id, e.embedding FROM image_embeddings e INNER JOIN images i ON i.id = e.image_id
             WHERE i.is_trashed = 0 AND e.image_id != ?",
        )?
        .query_map([except], |row| {
            let other = embeddings::from_blob(row.get_ref(1)?.as_blob()?);
            Ok(Match { id: row.get(0)?, cosine: dot(vector, &other) })
        })?
        .collect::<Result<_, _>>()?;
    found.retain(|m| m.cosine.is_finite());
    found.sort_by(|a, b| b.cosine.total_cmp(&a.cosine));
    found.truncate(limit);
    Ok(found)
}

/// Enough of the palette to compare by.
fn palette_of(db: &Connection, id: &str) -> rusqlite::Result<Vec<PaletteColor>> {
    db.prepare_cached(
        "SELECT hex_color, percentage FROM image_colors WHERE image_id = ? ORDER BY sort_order LIMIT 14",
    )?
    .query_map([id], |row| {
        Ok(PaletteColor {
            hex: row.get(0)?,
            percentage: row.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
        })
    })?
    .collect()
}

/// How much of one palette is in the other, whichever way round is less.
fn overlap(a: &[PaletteColor], b: &[PaletteColor]) -> Option<f64> {
    let one_way = |from: &[PaletteColor], to: &[PaletteColor]| {
        let to: Vec<_> = to.iter().filter_map(|c| rgb(&c.hex)).collect();
        if to.is_empty() {
            return None;
        }
        let (mut sum, mut total) = (0.0, 0.0);
        for color in from {
            let Some(from) = rgb(&color.hex) else {
                continue;
            };
            let best = to.iter().map(|to| closeness(from, *to)).fold(0.0, f64::max);
            sum += best * color.percentage;
            total += color.percentage;
        }
        (total > 0.0).then_some(sum / total)
    };
    Some(one_way(a, b)?.min(one_way(b, a)?))
}

// MARK: - Moodboards

/// How much a caption the model imagined counts beside the brief's own words.
const IMAGINED: f64 = 0.35;
const COLOR_WEIGHT: f64 = 0.16;
/// Wider than for a plain search, since imagined captions lift the best matches most.
const BOARD_WINDOW: f64 = 0.12;

/// The model has to give a picture this much to keep it,
const KEEP_SCORE: i64 = 5;
/// is asked about this many at most, at a few seconds each,
const MOST_JUDGED: usize = 20;
/// and only about this much of the board, from the bottom.
const DOUBTED: f64 = 0.5;

/// Perceptual hashes this close are the same shot.
const SAME_SHOT: u32 = 6;
const COHESION: f64 = 0.3;
const SEEDS: usize = 3;
/// A picture this much less like the seeds than most is matching the words, not the theme.
const OUTLIER: f64 = 0.12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoardStage {
    Analyzing,
    Searching,
    Verifying { current: usize, total: usize },
}

#[derive(Clone)]
struct Candidate {
    id: String,
    score: f64,
    vector: Vec<f32>,
}

/// Pictures that go with a brief and with each other. With `look`, the model checks the doubtful
/// ones by eye, which takes a minute or two.
pub fn moodboard(
    db: &Connection,
    ollama: &Ollama,
    prompt: &str,
    limit: usize,
    look: bool,
    mut progress: impl FnMut(BoardStage),
) -> Result<Vec<Match>> {
    static SEVERAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?-u:\b)(?:and|or)(?-u:\b)|[,+/]").expect("a pattern"));
    static NEGATED: LazyLock<Regex> = LazyLock::new(|| {
        let words = "no|not|without|avoid|except|exclude|excluding";
        Regex::new(&format!(r"(?i)(?-u:\b)(?:{words})(?-u:\b)")).expect("a pattern")
    });

    if !ollama.is_running() {
        return Ok(Vec::new());
    }
    progress(BoardStage::Analyzing);
    let brief = ollama.read_brief(prompt);
    // The model can see several themes, or things to leave out, where there are none. Believe it
    // only if the brief could mean that.
    let mut themes = vec![prompt.to_owned()];
    let mut exclusions = Vec::new();
    if let Some(brief) = &brief {
        if SEVERAL.is_match(prompt) {
            themes.clone_from(&brief.themes);
        }
        if NEGATED.is_match(prompt) {
            exclusions.clone_from(&brief.exclusions);
        }
    }

    progress(BoardStage::Searching);
    let each = if themes.len() > 1 {
        (limit as f64 * 1.5 / themes.len() as f64).ceil() as usize
    } else {
        limit
    };
    let mut lists = Vec::new();
    for theme in &themes {
        lists.push(for_theme(db, ollama, theme, each)?);
    }
    // One from each theme in turn, so each gets its share of the board.
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut seen = HashSet::new();
    let mut found: Vec<Candidate> = (0..longest)
        .flat_map(|n| lists.iter().filter_map(move |list| list.get(n)))
        .filter(|c| seen.insert(c.id.clone()))
        .cloned()
        .collect();

    if !exclusions.is_empty() {
        let mut kept = Vec::new();
        for candidate in found {
            if !mentions(db, &candidate.id, &exclusions)? {
                kept.push(candidate);
            }
        }
        found = kept;
    }

    let colors = match &brief {
        Some(brief) => ColorIntent::from_named(&brief.colors, brief.monochrome),
        None => ColorIntent::in_words(prompt),
    };
    let by_color = colors.monochrome || !colors.targets.is_empty();
    if by_color {
        for candidate in &mut found {
            if let Some(score) = colors.score(&palette_of(db, &candidate.id)?) {
                candidate.score += COLOR_WEIGHT * (score - 0.5);
            }
        }
    }
    if by_color || themes.len() == 1 {
        best_first(&mut found);
    }

    let mut board = choose_set(db, &found, limit)?;
    if look && !board.is_empty() {
        board = check_by_eye(
            db,
            ollama,
            board,
            &found,
            (prompt, &exclusions),
            limit,
            progress,
        )?;
    }
    Ok(board
        .into_iter()
        .map(|c| Match {
            id: c.id,
            cosine: c.score,
        })
        .collect())
}

fn best_first(candidates: &mut [Candidate]) {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
}

/// Whether the alt text or tags have any of these words in. Notes mention nearly everything, so
/// they'd rule out whole boards.
fn mentions(db: &Connection, id: &str, words: &[String]) -> Result<bool> {
    let text: Option<String> = db
        .prepare_cached(
            "SELECT i.alt_text || ' ' ||
               COALESCE((SELECT group_concat(t.name, ' ') FROM tags t
                         JOIN image_tags it ON it.tag_id = t.id WHERE it.image_id = i.id), '') AS txt
             FROM images i WHERE i.id = ?",
        )?
        .query_row([id], |row| row.get(0))
        .optional()?
        .flatten();
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Ok(false);
    };
    let text = text.to_lowercase();
    for word in words {
        let plain: String = word
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '-'))
            .collect();
        if Regex::new(&format!(r"(?i)(?-u:\b){}", regex::escape(&plain)))?.is_match(&text) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn for_theme(
    db: &Connection,
    ollama: &Ollama,
    theme: &str,
    limit: usize,
) -> Result<Vec<Candidate>> {
    let Some(vector) = ollama.embed_query(theme) else {
        return Ok(Vec::new());
    };
    let direct = to_f32(&normalized(&vector));
    let imagined: Vec<Vec<f32>> = ollama
        .imagine_captions(theme, 3)
        .iter()
        .filter_map(|caption| ollama.embed_query(caption))
        .filter(|v| v.len() == vector.len())
        .map(|v| to_f32(&normalized(&v)))
        .collect();

    let pool = (limit * 3).max(limit + 16).min(200);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for query in std::iter::once(&direct).chain(&imagined) {
        for hit in nearest(db, query, pool)? {
            if !seen.insert(hit.id.clone()) {
                continue;
            }
            let Some(vector) = embeddings::get(db, &hit.id)? else {
                continue;
            };
            let cosine = dot(&direct, &vector);
            if !cosine.is_finite() {
                continue;
            }
            let best = imagined
                .iter()
                .map(|i| dot(i, &vector))
                .fold(-1.0, f64::max);
            let score = if best > -1.0 {
                (1.0 - IMAGINED) * cosine + IMAGINED * best
            } else {
                cosine
            };
            found.push(Candidate {
                id: hit.id,
                score,
                vector,
            });
        }
    }
    best_first(&mut found);
    if let Some(best) = found.first() {
        let floor = LEAST_COSINE.max(best.score - BOARD_WINDOW);
        found.retain(|c| c.score >= floor);
    }
    Ok(found)
}

/// Picks a set rather than the best few: one of each shot, that look like they belong together.
fn choose_set(db: &Connection, found: &[Candidate], limit: usize) -> Result<Vec<Candidate>> {
    if found.len() <= 1 {
        return Ok(found[..found.len().min(limit)].to_vec());
    }
    let mut looks: HashMap<&str, (Option<u64>, Vec<PaletteColor>)> = HashMap::new();
    for candidate in found {
        let hash: Option<Vec<u8>> = db
            .prepare_cached("SELECT phash FROM images WHERE id = ?")?
            .query_row([&candidate.id], |row| row.get(0))
            .optional()?
            .flatten();
        let hash = hash.and_then(|h| phash::from_blob(&h));
        looks.insert(&candidate.id, (hash, palette_of(db, &candidate.id)?));
    }

    let mut unique: Vec<&Candidate> = Vec::new();
    for candidate in found {
        let hash = looks[candidate.id.as_str()].0;
        let same = |other: &&Candidate| {
            hash.zip(looks[other.id.as_str()].0)
                .is_some_and(|(a, b)| (a ^ b).count_ones() <= SAME_SHOT)
        };
        if !unique.iter().any(same) {
            unique.push(candidate);
        }
    }
    if unique.len() <= SEEDS {
        return Ok(unique.into_iter().take(limit).cloned().collect());
    }

    // Whether they're described alike, share colours and are laid out alike. Colours are what
    // people judge a board by first.
    let affinity = |a: &Candidate, b: &Candidate| {
        let words = likeness(dot(&a.vector, &b.vector));
        let ((hash_a, colors_a), (hash_b, colors_b)) =
            (&looks[a.id.as_str()], &looks[b.id.as_str()]);
        let layout = hash_a
            .zip(*hash_b)
            .map_or(words, |(a, b)| phash::similarity(a, b));
        let colors = overlap(colors_a, colors_b).unwrap_or(words);
        0.6 * words + 0.2 * colors + 0.2 * layout
    };
    let rest = unique.split_off(SEEDS);
    let mut picked = unique;
    let to_seeds: Vec<f64> = rest
        .iter()
        .map(|c| {
            picked
                .iter()
                .map(|p| affinity(c, p))
                .fold(f64::NEG_INFINITY, f64::max)
        })
        .collect();
    let mut sorted = to_seeds.clone();
    sorted.sort_by(f64::total_cmp);
    let gate = sorted[sorted.len() / 2] - OUTLIER;
    let mut left: Vec<&Candidate> = rest
        .into_iter()
        .zip(to_seeds)
        .filter(|(_, a)| *a >= gate)
        .map(|(c, _)| c)
        .collect();

    while picked.len() < limit && !left.is_empty() {
        let (mut best, mut best_score) = (0, f64::NEG_INFINITY);
        for (n, candidate) in left.iter().enumerate() {
            let together = picked
                .iter()
                .fold(0.0, |sum, p| sum + affinity(candidate, p));
            let score = candidate.score + COHESION * (together / picked.len() as f64);
            if score > best_score {
                (best, best_score) = (n, score);
            }
        }
        picked.push(left.remove(best));
    }
    Ok(picked.into_iter().cloned().collect())
}

/// Shows the model the weaker half of the board, and swaps what it turns down for others it doesn't.
/// If it can't say, the picture stays.
fn check_by_eye(
    db: &Connection,
    ollama: &Ollama,
    mut board: Vec<Candidate>,
    found: &[Candidate],
    (prompt, exclusions): (&str, &[String]),
    limit: usize,
    mut progress: impl FnMut(BoardStage),
) -> Result<Vec<Candidate>> {
    let on_board: HashSet<String> = board.iter().map(|c| c.id.clone()).collect();
    let mut spare = found.iter().filter(|c| !on_board.contains(&c.id));
    let doubted = ((board.len() as f64 * DOUBTED).ceil() as usize).min(MOST_JUDGED);
    best_first(&mut board);
    let doubtful = board.split_off(board.len() - doubted);
    let mut kept = board;

    let mut judged = 0;
    let fits = |candidate: &Candidate, judged: &mut usize| -> Result<bool> {
        let Some(image) = images::get(db, &candidate.id)? else {
            return Ok(false);
        };
        let path = image
            .thumbnail_path
            .filter(|p| !p.is_empty())
            .unwrap_or(image.original_path);
        if path.is_empty() {
            return Ok(false);
        }
        *judged += 1;
        Ok(ollama
            .judge(Path::new(&path), prompt, exclusions)
            .is_none_or(|score| score >= KEEP_SCORE))
    };
    let total = doubtful.len();
    for (n, candidate) in doubtful.into_iter().enumerate() {
        progress(BoardStage::Verifying {
            current: n + 1,
            total,
        });
        if judged >= MOST_JUDGED || fits(&candidate, &mut judged)? {
            kept.push(candidate);
            continue;
        }
        while judged < MOST_JUDGED && kept.len() < limit {
            let Some(next) = spare.next() else { break };
            if fits(next, &mut judged)? {
                kept.push(next.clone());
                break;
            }
        }
    }
    kept.truncate(limit);
    Ok(kept)
}

// MARK: - Similar pictures

/// Most pictures compared by colour.
const POOL: usize = 520;
/// Palettes have to share this much when colour is what's asked for.
const LEAST_OVERLAP: f64 = 0.42;
/// Up to here a palette is as good as grey.
const GREY: f64 = 0.11;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoneSimilar {
    OllamaUnavailable,
    EmbeddingFailed,
    NothingToCompare,
    /// Nothing is as close as Settings ask for.
    BelowThreshold,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimilarAbout {
    pub had_embedding: bool,
    /// Others that could have been found.
    pub others: usize,
    pub prefs: SimilarityPrefs,
    pub by_color: bool,
}

pub struct Similar {
    /// Best first, with how alike they are described, 0 to 1.
    pub matches: Vec<(Image, f64)>,
    pub none: Option<NoneSimilar>,
    pub about: Option<SimilarAbout>,
}

/// The likeness shown on a picture. With a floor it's how far above that it is.
pub fn likeness_percent(cosine: f64, floor: Option<f64>) -> i64 {
    let share = match floor {
        None => likeness(cosine),
        Some(floor) if 1.0 - floor <= 1e-6 => return 100,
        Some(floor) => ((cosine - floor) / (1.0 - floor)).clamp(0.0, 1.0),
    };
    (share * 100.0 + 0.5).floor() as i64
}

fn hues(first: (Option<i64>, Option<f64>), second: (Option<i64>, Option<f64>)) -> Hues {
    let hue =
        |(bin, share): (Option<i64>, Option<f64>)| Some((usize::try_from(bin?).ok()?, share?));
    Hues {
        first: hue(first),
        second: hue(second),
    }
}

fn hues_of(image: &Image) -> Hues {
    hues(
        (image.indexed_hue_bucket, image.indexed_hue_strength),
        (image.indexed_hue_bucket_2, image.indexed_hue_strength_2),
    )
}

/// Pictures described like this one, that look like it. `by_color` puts its colours first.
pub fn similar(db: &Connection, ollama: &Ollama, id: &str, by_color: bool) -> Result<Similar> {
    let nothing = |none, about| {
        Ok(Similar {
            matches: Vec::new(),
            none: Some(none),
            about,
        })
    };
    let prefs = similarity::load(db)?;
    let limit = prefs.max_results as usize;
    let had_embedding = embeddings::exists(db, id)?;
    if !ollama.is_running() {
        return nothing(NoneSimilar::OllamaUnavailable, None);
    }
    if !had_embedding && !embeddings::refresh(db, ollama, id).unwrap_or(false) {
        return nothing(NoneSimilar::EmbeddingFailed, None);
    }
    let Some(vector) = embeddings::get(db, id)? else {
        return nothing(NoneSimilar::EmbeddingFailed, None);
    };
    let others: i64 = db.query_row(
        "SELECT COUNT(*) as c FROM image_embeddings e INNER JOIN images i ON i.id = e.image_id
         WHERE i.is_trashed = 0 AND e.image_id != ?",
        [id],
        |row| row.get(0),
    )?;
    let others = others as usize;
    let about = Some(SimilarAbout {
        had_embedding,
        others,
        prefs,
        by_color,
    });
    if others == 0 {
        return nothing(NoneSimilar::NothingToCompare, about);
    }

    let pool = if by_color {
        (others + 200).clamp(POOL, 4000)
    } else if prefs.floor.is_some() {
        (limit * 12).max(limit + 64).min(800)
    } else {
        (limit * 6).max(limit + 32)
    };
    // 1.6.0 takes the distance itself from 1 here, and the floors in Settings are set by that.
    let ranked: Vec<Match> = nearest_rows(db, &vector, pool)
        .unwrap_or_default()
        .into_iter()
        .filter(|(other, _)| other != id)
        .map(|(id, distance)| Match {
            id,
            cosine: (1.0 - distance).max(-1.0),
        })
        .collect();
    let ranked = if ranked.is_empty() {
        compare_all(db, &vector, pool, id)?
    } else {
        ranked
    };

    let Some(source) = images::get(db, id)? else {
        return nothing(NoneSimilar::EmbeddingFailed, about);
    };
    let hash = source.phash.as_deref().and_then(phash::from_blob);
    let mut colors = palette_of(db, id)?;
    let mut source_hues = hues_of(&source);
    if by_color && let Some(thumbnail) = source.thumbnail_path.as_ref().filter(|p| !p.is_empty()) {
        // Older libraries can be without these.
        let picture = Source::File(Path::new(thumbnail));
        let index = || color_index::compute(picture);
        if colors.is_empty() {
            images::set_colors(db, id, &palette::extract(picture))?;
            if let Some(index) = index() {
                images::set_color_index(db, id, &index)?;
            }
            colors = palette_of(db, id)?;
        }
        if source_hues.first.is_none()
            && let Some(index) = index()
        {
            images::set_color_index(db, id, &index)?;
            source_hues = hues(
                (index.hue_bucket.map(|b| b as i64), index.hue_strength),
                (index.hue_bucket_2.map(|b| b as i64), index.hue_strength_2),
            );
        }
    }
    let colorfulness = super::prompt_color::colorfulness;
    let is_grey = colorfulness(&colors).is_some_and(|c| c <= GREY);
    let floor = prefs.floor.map(|f| f.min_cosine());

    let mut scored: Vec<(Image, f64, f64)> = Vec::new();
    for hit in &ranked {
        if floor.is_some_and(|floor| hit.cosine < floor) || likeness_percent(hit.cosine, floor) == 0
        {
            continue;
        }
        let Some(image) = images::get(db, &hit.id)?.filter(|i| !i.is_trashed) else {
            continue;
        };
        let words = likeness(hit.cosine);
        let other_hash = image.phash.as_deref().and_then(phash::from_blob);
        let layout = hash
            .zip(other_hash)
            .map_or(0.0, |(a, b)| phash::similarity(a, b));

        let mut color = None;
        if by_color || !colors.is_empty() {
            let others = palette_of(db, &hit.id)?;
            color = overlap(&colors, &others).map(|mut share| {
                if source_hues.first.is_some() {
                    share *= source_hues.agreement(&hues_of(&image));
                }
                if is_grey && colorfulness(&others).is_some_and(|c| c > 0.2) {
                    share *= 0.55;
                }
                share.clamp(0.0, 1.0)
            });
        }
        let score = match color {
            Some(color) if by_color && color < LEAST_OVERLAP => continue,
            Some(color) if by_color => 0.7 * color + 0.25 * words + 0.05 * layout,
            Some(color) => 0.6 * words + 0.15 * layout + 0.25 * color,
            None => (0.6 + 0.25) * words + 0.15 * layout,
        };
        scored.push((image, words, score));
        if scored.len() >= POOL * 2 {
            break;
        }
    }
    scored.sort_by(|a, b| b.2.total_cmp(&a.2));
    scored.truncate(limit);
    if scored.is_empty() && prefs.floor.is_some() {
        return nothing(NoneSimilar::BelowThreshold, about);
    }
    let matches = scored
        .into_iter()
        .map(|(image, words, _)| (image, words))
        .collect();
    Ok(Similar {
        matches,
        none: None,
        about,
    })
}

/// Everything about a picture that search goes by: its hash, if it hasn't one, and its vector.
pub fn index(db: &Connection, ollama: &Ollama, id: &str, picture: &Path) -> Result<bool> {
    let Some(image) = images::get(db, id)? else {
        return Ok(false);
    };
    if image.phash.is_none()
        && let Some(hash) = phash::compute(Source::File(picture))
    {
        images::set_phash(db, id, &phash::to_blob(hash))?;
    }
    Ok(embeddings::refresh(db, ollama, id)?)
}
