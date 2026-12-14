use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../assets/cornisa.ico");
    // Somewhere under target/<profile>/build: how deep depends on the version of Cargo.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let build = out.ancestors().find(|p| p.ends_with("build")).expect("a build folder");
    let release = build.ancestors().nth(2).expect("the target folder").join("release");
    for name in ["cornisa.exe", "cornisa-guardian.exe"] {
        let from = release.join(name);
        println!("cargo:rerun-if-changed={}", from.display());
        // Empty when they have not been built: enough for the tests, and the installer says so.
        std::fs::write(out.join(name), std::fs::read(&from).unwrap_or_default()).unwrap();
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("../../assets/cornisa.ico").set("FileDescription", "Instalador de Cornisa").set("ProductName", "Cornisa");
    r.set_manifest(&std::fs::read_to_string(Path::new("setup.manifest")).unwrap());
    r.compile().expect("the Windows SDK has rc.exe");
}
