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
    // Each binary chooses the code that runs from flash (link.x includes xip-sections.x from this directory).
    // CTRL87_ALL_SRAM=1 links every binary with link/sram (no patterns), for comparing the loop rate with XIP.
    println!("cargo:rerun-if-env-changed=CTRL87_ALL_SRAM");
    let all_sram = std::env::var("CTRL87_ALL_SRAM").is_ok_and(|v| v == "1");
    println!("cargo:rustc-env=CTRL87_VARIANT={}", if all_sram { ", all SRAM" } else { "" });
    println!("cargo:rerun-if-changed=link/sram/xip-sections.x");
    for (bin, app) in [("ctrl87-m3", "m3"), ("ctrl87-rmk", "rmk")] {
        let link = if all_sram { "sram" } else { app };
        println!("cargo:rustc-link-arg-bin={bin}=-L{dir}/link/{link}");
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
