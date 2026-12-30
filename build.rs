use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    // Gives the settings window modern controls and declares support for Windows 10 and 11.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("Snapich")).expect("could not embed the manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
