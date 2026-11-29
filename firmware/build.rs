fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search={dir}");
    // The keyboard images boot from flash (link.x); the RAM probe is run by the ROM loader from SRAM (link-ram.x).
    for bin in ["ctrl87-m3", "ctrl87-rmk"] {
        println!("cargo:rustc-link-arg-bin={bin}=-Tlink.x");
    }
    println!("cargo:rustc-link-arg-bin=ctrl87-probe=-Tlink-ram.x");
    println!("cargo:rerun-if-changed=link.x");
    println!("cargo:rerun-if-changed=link-ram.x");
    println!("cargo:rerun-if-changed=link/sram-common.x");
    // Each binary has its own SRAM allowlist (`link/<app>/sram-sections.x`) next to the shared `link/sram-common.x`.
    for (bin, app) in [("ctrl87-m3", "m3"), ("ctrl87-rmk", "rmk")] {
        println!("cargo:rustc-link-arg-bin={bin}=-L{dir}/link");
        println!("cargo:rustc-link-arg-bin={bin}=-L{dir}/link/{app}");
        println!("cargo:rerun-if-changed=link/{app}/sram-sections.x");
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
