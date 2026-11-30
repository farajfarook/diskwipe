//! 1. Embeds a Windows application manifest so the GUI uses Common Controls v6
//!    (native themed buttons, list views, progress bars), the real OS version, the UTF-8
//!    code page and "asInvoker" (no UAC prompt at start; the GUI offers "Restart as
//!    administrator").
//! 2. Sets DISKWIPE_VERSION: the crate version, plus "-build.N" when CI passes
//!    DISKWIPE_BUILD=N (the GitHub Actions run number used for the release tag).
use embed_manifest::{embed_manifest, manifest::DpiAwareness, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // System DPI awareness matches how winsafe scales control positions (gui::dpi).
        embed_manifest(new_manifest("FarajFarook.diskwipe").dpi_awareness(DpiAwareness::System))
            .expect("unable to embed manifest");
    }
    let mut version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    if let Some(build) = std::env::var("DISKWIPE_BUILD")
        .ok()
        .filter(|b| !b.is_empty())
    {
        version = format!("{version}-build.{build}");
    }
    println!("cargo:rustc-env=DISKWIPE_VERSION={version}");
    println!("cargo:rerun-if-env-changed=DISKWIPE_BUILD");
    println!("cargo:rerun-if-changed=build.rs");
}
