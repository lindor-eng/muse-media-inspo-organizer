//! A 64-bit fingerprint that stays nearly the same when a picture is resized or recompressed.

use crate::pictures::{Fit, Resize, Source, Steps, pixels};

/// Which of 8 × 8 grey squares are at least as light as their average. `None` if unreadable.
pub fn compute(source: Source) -> Option<u64> {
    let resize = Resize {
        width: 8,
        height: 8,
        fit: Fit::Fill,
        only_shrink: false,
    };
    let grey = pixels(
        source,
        Steps {
            resize: Some(resize),
            grey: true,
            on_white: false,
            wide: false,
        },
    )
    .ok()?;
    if grey.data.len() != 64 {
        return None;
    }
    let sum: u32 = grey.data.iter().map(|&p| u32::from(p)).sum();
    let mean = f64::from(sum) / 64.0;
    let bits = grey.data.iter().enumerate();
    Some(bits.fold(0, |hash, (i, &p)| {
        hash | u64::from(f64::from(p) >= mean) << i
    }))
}

/// How it's stored in `images.phash`.
pub fn to_blob(hash: u64) -> [u8; 8] {
    hash.to_be_bytes()
}

pub fn from_blob(blob: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(blob.get(..8)?.try_into().ok()?))
}

/// 1 for identical, 0 for opposite.
pub fn similarity(a: u64, b: u64) -> f64 {
    1.0 - f64::from((a ^ b).count_ones()) / 64.0
}
