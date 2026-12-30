//! How close "similar images" have to be, and how many to show. Kept in the library, as 1.6.0 does.

use anyhow::Result;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::sync::schema::setting;

const KEY: &str = "visual_similarity_prefs";
const DEFAULT_RESULTS: i64 = 14;
const RESULTS: (i64, i64) = (4, 48);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Likeness {
    /// Shown as "Narrow".
    Broad,
    /// Shown as "Close".
    Balanced,
    Strict,
}

impl Likeness {
    /// The least cosine that counts.
    pub fn min_cosine(self) -> f64 {
        match self {
            Self::Broad => 0.41,
            Self::Balanced => 0.44,
            Self::Strict => 0.6,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Broad => "broad",
            Self::Balanced => "balanced",
            Self::Strict => "strict",
        }
    }

    /// Today's names and those of an earlier version.
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "broad" | "low" => Some(Self::Broad),
            "balanced" | "medium" => Some(Self::Balanced),
            "strict" | "high" => Some(Self::Strict),
            _ => None,
        }
    }

    /// From when this was a slider.
    fn from_cosine(cosine: f64) -> Self {
        if cosine <= 0.425 {
            Self::Broad
        } else if cosine <= 0.52 {
            Self::Balanced
        } else {
            Self::Strict
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimilarityPrefs {
    /// `None` shows the closest however far off they are: "Wide".
    pub floor: Option<Likeness>,
    pub max_results: i64,
}

impl Default for SimilarityPrefs {
    fn default() -> Self {
        Self {
            floor: None,
            max_results: DEFAULT_RESULTS,
        }
    }
}

impl SimilarityPrefs {
    pub fn min_cosine(&self) -> f64 {
        self.floor.map_or(0.0, Likeness::min_cosine)
    }

    pub fn to_json(&self) -> Value {
        let cosine = self.floor.map_or(json!(0), |f| json!(f.min_cosine()));
        json!({
            "similarityFloor": self.floor.map(Likeness::name),
            "minCosine": cosine,
            "maxResults": self.max_results,
        })
    }
}

/// What JavaScript's `Number()` makes of a saved value; not-a-number is 0, which callers replace.
fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn rounded(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

fn parse(saved: &str) -> Option<SimilarityPrefs> {
    let Value::Object(saved) = serde_json::from_str(saved).ok()? else {
        return None;
    };
    let floor = if let Some(floor) = saved.get("similarityFloor") {
        Likeness::parse(floor)
    } else if !(saved.contains_key("minCosineEnabled") || saved.contains_key("matchStrength"))
        || saved.get("minCosineEnabled") == Some(&Value::Bool(false))
    {
        None
    } else {
        saved
            .get("matchStrength")
            .and_then(Likeness::parse)
            .or_else(|| {
                let cosine = number(saved.get("minCosine"));
                let cosine = if cosine == 0.0 {
                    Likeness::Balanced.min_cosine()
                } else {
                    cosine
                };
                Some(Likeness::from_cosine(cosine))
            })
    };
    let results = saved
        .get("maxResults")
        .map_or(DEFAULT_RESULTS, |v| rounded(number(Some(v))));
    let results = if results == 0 {
        DEFAULT_RESULTS
    } else {
        results
    };
    Some(SimilarityPrefs {
        floor,
        max_results: results.clamp(RESULTS.0, RESULTS.1),
    })
}

pub fn load(db: &Connection) -> rusqlite::Result<SimilarityPrefs> {
    Ok(setting(db, KEY)?
        .and_then(|saved| parse(&saved))
        .unwrap_or_default())
}

/// What to change; `None` leaves it as it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Changes {
    pub floor: Option<Option<Likeness>>,
    pub max_results: Option<i64>,
}

pub fn save(db: &Connection, changes: Changes) -> Result<SimilarityPrefs> {
    let was = load(db)?;
    let results = changes.max_results.unwrap_or(was.max_results);
    let results = if results > 0 {
        results
    } else {
        DEFAULT_RESULTS
    };
    let now = SimilarityPrefs {
        floor: changes.floor.unwrap_or(was.floor),
        max_results: results.clamp(RESULTS.0, RESULTS.1),
    };
    // In 1.6.0's order, so a library it reads is one it could have written.
    let cosine = now.floor.map_or("0".into(), |f| f.min_cosine().to_string());
    let floor = serde_json::to_string(&now.floor)?;
    let saved = format!(
        r#"{{"similarityFloor":{floor},"minCosine":{cosine},"maxResults":{}}}"#,
        now.max_results
    );
    db.execute(
        "INSERT INTO settings(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![KEY, saved],
    )?;
    Ok(now)
}
