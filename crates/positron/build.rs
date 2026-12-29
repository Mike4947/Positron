#[path = "../../build-support/resources.rs"]
mod resources;

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=../../build-support/resources.rs");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let icons = &[(1, "positron.ico"), (2, "positron-high.ico")];
    let programs = [("positron", "Positron command line"), ("positron-tray", "Positron")];
    for (name, description) in programs {
        let file_name = format!("{name}.exe");
        let program = resources::Program { description, file_name: &file_name, icons };
        let path = resources::write(&root, &program);
        println!("cargo:rustc-link-arg-bin={name}={}", path.display());
    }
    // The stand-in Electron app used by the tests exports the Node.js function
    // that a real one does.
    println!("cargo:rustc-link-arg-examples=/EXPORT:napi_create_function");
    for flag in resources::LINK_FLAGS {
        println!("cargo:rustc-link-arg={flag}");
    }
}
