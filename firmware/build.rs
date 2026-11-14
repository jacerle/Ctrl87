fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search={dir}");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rerun-if-changed=link.x");
    // Each binary chooses the code that runs from flash (link.x includes xip-sections.x from this directory).
    for (bin, app) in [("ctrl87-m3", "m3"), ("ctrl87-rmk", "rmk")] {
        println!("cargo:rustc-link-arg-bin={bin}=-L{dir}/link/{app}");
        println!("cargo:rerun-if-changed=link/{app}/xip-sections.x");
    }
    #[cfg(feature = "rmk")]
    vial_definition(&dir);
}

/// Vial reads the keyboard definition from the firmware, xz-compressed.
#[cfg(feature = "rmk")]
fn vial_definition(dir: &str) {
    use std::io::Read;
    let path = format!("{dir}/src/bin/rmk/vial.json");
    println!("cargo:rerun-if-changed={path}");
    let json = std::fs::read(&path).unwrap();
    let mut compressed = Vec::new();
    xz2::read::XzEncoder::new(&json[..], 9).read_to_end(&mut compressed).unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{out}/vial.json.xz"), compressed).unwrap();
}
