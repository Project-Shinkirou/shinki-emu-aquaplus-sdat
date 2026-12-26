use shinki_emu_aquaplus_sdat::texture::Texture;
use std::{env, fs, io};
fn main() -> io::Result<()> {
    for dir in env::args_os().skip(1) {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "tex") {
                let data = fs::read(&path)?;
                let tex = Texture::read(&data)
                    .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
                println!(
                    "{} {}x{} {} bytes",
                    path.file_name().unwrap().to_string_lossy(),
                    tex.width,
                    tex.height,
                    tex.pixels.len()
                );
            }
        }
    }
    Ok(())
}
