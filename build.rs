use shinki_emu_build::{write_core_build_manifest, BuildAsset, CoreBuildManifest};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for file in [
        ".shinki/core.toml",
        ".shinki/runtime.json",
        "LICENSE-GPL-3.0",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-env-changed=SHINKI_EMU_PRODUCT_VERSION");
    println!("cargo:rerun-if-env-changed=SHINKI_EMU_PRODUCT_SOURCE_COMMIT");
    let id = "shinki.emu.aquaplus-sdat";
    let mut manifest = CoreBuildManifest::new(id, "rust-cdylib")?;
    manifest.licenses.push(BuildAsset {
        source: Path::new(env!("CARGO_MANIFEST_DIR")).join("LICENSE-GPL-3.0"),
        dest: format!("licenses/{id}/LICENSE-GPL-3.0"),
    });
    for file in ["LICENSE-MIT", "LICENSE-APACHE"] {
        let path = format!("vendor/opus-decoder/{file}");
        println!("cargo:rerun-if-changed={path}");
        manifest.licenses.push(BuildAsset {
            source: Path::new(env!("CARGO_MANIFEST_DIR")).join(path),
            dest: format!("licenses/opus-decoder/{file}"),
        });
    }
    write_core_build_manifest(&manifest)?;
    Ok(())
}
