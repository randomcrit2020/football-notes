//! Keeps `ort` from rebuilding on every build.
//!
//! `ort-sys` links its DLLs (DirectML, the CUDA providers) into `target/<profile>`, `examples`
//! and `deps`, and asks cargo to rebuild when any of those links change. Recent cargo has no
//! `deps` folder there, so `ort-sys` makes no link in it, yet still watches it: the missing link
//! makes `ort` (and everything above it) rebuild every time. With the folder present the links
//! are made and the build stays fresh. The profile folder is found as `ort-sys` finds it, from
//! this script's `OUT_DIR` (`target/<profile>/build/<crate>/<hash>/out`, or
//! `target/<profile>/build/<crate>-<hash>/out` on older cargo).

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(out) = std::env::var_os("OUT_DIR").map(PathBuf::from) else { return };
    let mut up = out.ancestors().skip(2);
    let profile = if up.next().is_some_and(|p| p.ends_with("football-notes-vision")) { up.nth(1) } else { up.next() };
    if let Some(profile) = profile.filter(|p| p.join("build").is_dir()) {
        let _ = std::fs::create_dir_all(profile.join("deps"));
    }
}
