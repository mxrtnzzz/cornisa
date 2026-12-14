fn main() {
    println!("cargo:rerun-if-changed=../../assets/cornisa.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("../../assets/cornisa.ico").set("FileDescription", "Guardián de Cornisa").set("ProductName", "Cornisa");
    r.compile().expect("the Windows SDK has rc.exe");
}
