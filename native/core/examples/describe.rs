//! What Muse makes of each picture, one JSON line each, for `parity/pictures.mjs` to compare with
//! 1.6.0. Usage: describe <folder for thumbnails> <picture>...

use std::path::Path;

use muse_core::pictures::{Source, dimensions, save_thumbnail};
use muse_core::{color_index, palette, phash};
use serde_json::json;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("a folder for thumbnails");
    for (n, path) in args.enumerate() {
        let source = Source::File(Path::new(&path));
        let thumbnail = Path::new(&out).join(format!("{n}.webp"));
        let made = save_thumbnail(source, &thumbnail);
        if let Err(e) = &made {
            eprintln!("{path}: {e}");
        }
        let ix = color_index::compute(source);
        println!(
            "{}",
            json!({
                "size": dimensions(source).ok(),
                "thumbnail": made.is_ok(),
                "phash": phash::compute(source).map(|h| format!("{h:016x}")),
                "palette": palette::extract(source).iter().map(|c| json!([c.hex, c.percentage])).collect::<Vec<_>>(),
                "index": ix.map(|i| json!([
                    i.chromatic as u8, i.hue_bucket, i.hue_strength, i.hue_degrees, i.hue_bucket_2, i.hue_strength_2,
                ])),
            })
        );
    }
}
