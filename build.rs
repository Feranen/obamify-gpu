//! Packs a user-provided `FFmpeg/` folder (project root) next to the built executable, so the
//! video export finds it. Nothing happens if the folder does not exist.
use std::{env, fs, io, path::Path};

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), dest)?; // keeps the executable bit on unix
        }
    }
    Ok(())
}

fn main() {
    println!("cargo:rerun-if-changed=FFmpeg");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET").map_or(false, |t| t.contains("wasm32")) {
        return;
    }
    let root = env::var("CARGO_MANIFEST_DIR").unwrap();
    let src = Path::new(&root).join("FFmpeg");
    if !src.is_dir() {
        return;
    }
    // OUT_DIR = target/<profile>/build/<pkg>-<hash>/out  ->  target/<profile>
    let out = env::var("OUT_DIR").unwrap();
    if let Some(profile_dir) = Path::new(&out).ancestors().nth(3) {
        if let Err(e) = copy_dir(&src, &profile_dir.join("FFmpeg")) {
            println!("cargo:warning=could not copy FFmpeg folder: {e}");
        }
    }
}
