#[path = "../../build-support/resources.rs"]
mod resources;

use std::path::{Path, PathBuf};
use std::{env, fs};

/// Embeds the release programs. `scripts/build.ps1` builds them first and sets
/// `POSITRON_PAYLOAD`. Without it the installer still compiles, for Clippy and
/// tests, but refuses to install.
fn main() {
    println!("cargo:rerun-if-env-changed=POSITRON_PAYLOAD");
    println!("cargo:rerun-if-changed=../../build-support/resources.rs");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let payload = env::var_os("POSITRON_PAYLOAD").map(PathBuf::from);
    for name in ["positron.exe", "positron-tray.exe"] {
        let bytes = payload.as_ref().map_or_else(Vec::new, |dir| {
            let path = dir.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        });
        fs::write(out.join(name), bytes).unwrap();
    }

    let program = resources::Program {
        description: "Positron Setup",
        file_name: "PositronSetup.exe",
        icons: &[(1, "positron.ico")],
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rustc-link-arg-bins={}", resources::write(&root, &program).display());
    for flag in resources::LINK_FLAGS {
        println!("cargo:rustc-link-arg-bins={flag}");
    }
}
