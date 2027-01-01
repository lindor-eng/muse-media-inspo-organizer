//! Lists the icons in `assets/icons` for `src/assets.rs` to build in, and gives the Windows program
//! its own icon and what Explorer says about it.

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
    describe();
}

/// GPUI gives the window the icon numbered 1, and has a manifest of its own.
fn describe() {
    println!("cargo::rerun-if-changed=windows/muse.ico");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let part = |name| env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap();
    let numbers = format!("{},{},{},0", part("MAJOR"), part("MINOR"), part("PATCH"));
    let icon = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("windows/muse.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let about = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Brian Lin"
      VALUE "FileDescription", "Muse"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "Muse"
      VALUE "OriginalFilename", "Muse.exe"
      VALUE "ProductName", "Muse"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 0x04B0
  END
END
"#
    );
    let to = Path::new(&env::var("OUT_DIR").unwrap()).join("muse.rc");
    fs::write(&to, about).unwrap();
    embed_resource::compile_for(&to, ["muse"], embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
