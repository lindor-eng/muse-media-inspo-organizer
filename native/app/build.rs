//! Lists the icons in `assets/icons` for `src/assets.rs` to build in.

use std::{env, fs, path::Path};

fn main() {
    let folder = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/icons");
    println!("cargo::rerun-if-changed={}", folder.display());
    let mut names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.retain(|name| name.ends_with(".svg"));
    names.sort();
    let rows = names
        .iter()
        .map(|name| format!("    ({name:?}, include_bytes!({:?})),\n", folder.join(name)));
    let list = format!(
        "static ICONS: &[(&str, &[u8])] = &[\n{}];\n",
        rows.collect::<String>()
    );
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("icons.rs"),
        list,
    )
    .unwrap();
}
