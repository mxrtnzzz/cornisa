use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../assets/cornisa.ico");
    // Somewhere under target/<profile>/build: how deep depends on the version of Cargo.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let build = out.ancestors().find(|p| p.ends_with("build")).expect("a build folder");
    let release = build.ancestors().nth(2).expect("the target folder").join("release");
    // Cornisa Files is built in its own repository, beside this one.
    println!("cargo:rerun-if-env-changed=CORNISA_FILES_TARGET");
    let files = std::env::var_os("CORNISA_FILES_TARGET")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../cornisa-files/target/release"));
    let carried = ["cornisa.exe", "cornisa-guardian.exe"].map(|n| (release.join(n), n));
    let filed = ["rustyfiles.exe", "directlook.exe"].map(|n| (files.join(n), n));
    for (from, name) in carried.into_iter().chain(filed) {
        println!("cargo:rerun-if-changed={}", from.display());
        // Empty when they have not been built: enough for the tests, and the installer says so.
        std::fs::write(out.join(name), std::fs::read(&from).unwrap_or_default()).unwrap();
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("../../assets/cornisa.ico").set("FileDescription", "Instalador de Cornisa").set("ProductName", "Cornisa");
    r.set_manifest(&std::fs::read_to_string(Path::new("setup.manifest")).unwrap());
    r.compile().expect("the Windows SDK has rc.exe");
}
