use super::Archive;
use shinki_emu_sdk::vfs::{self, Entry, Format, ReadCache, ReadOnlyVfs};
use std::{
    io::{ErrorKind, Result},
    path::Path,
    sync::Mutex,
};

struct Browse<F> {
    archive: Mutex<Archive<F>>,
    slots: Vec<(String, u64, usize)>,
    cache: ReadCache,
}

pub(crate) fn mount(path: &Path) -> Result<Box<dyn ReadOnlyVfs>> {
    vfs::mount_archives_recursive(path, &["pck", "sdat"], 5, |path| {
        let archive = Archive::open(path)?;
        browse(archive)
    })
}

pub(crate) fn mount_tree(tree: vfs::abi::FileTreeV1) -> Result<vfs::Vfs> {
    // SAFETY: VfsV1 keeps the borrowed host tree live until this mount closes.
    let tree = unsafe { vfs::FileTreeVfs::new(tree)? };
    tree.mount_archives_recursive(&["pck", "sdat"], 5, |_, reader| {
        let len = reader.len();
        let archive = Archive::from_reader(reader, len)?;
        browse(archive)
    })
}

fn browse<F: std::io::Read + std::io::Seek + 'static>(archive: Archive<F>) -> Result<vfs::Vfs> {
    let mut slots: Vec<_> = archive
        .entries
        .iter()
        .map(|(name, &(start, size))| {
            (
                String::from_utf8_lossy(name).replace('\\', "/"),
                start,
                size,
            )
        })
        .collect();
    slots.sort_unstable();
    Ok(Box::new(Browse {
        archive: Mutex::new(archive),
        slots,
        cache: ReadCache::default(),
    }))
}

fn formats(name: &str) -> Vec<Format> {
    match name.rsplit('.').next() {
        Some("tex") => vec![Format::Png],
        Some("bin") if name.ends_with(".mes.bin") => vec![Format::Utf8],
        Some("bgm" | "voice" | "se" | "opus") => vec![Format::Wav],
        _ => vfs::formats_for(name),
    }
}

impl<F: std::io::Read + std::io::Seek> ReadOnlyVfs for Browse<F> {
    fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self
            .slots
            .iter()
            .enumerate()
            .map(|(index, (name, _, size))| Entry {
                id: index as u64 + 1,
                path: name.clone(),
                size: *size as u64,
                formats: formats(name),
            })
            .collect())
    }

    fn read(&self, id: u64, format: Format, offset: u64, dst: &mut [u8]) -> Result<usize> {
        let index = usize::try_from(id)
            .ok()
            .and_then(|v| v.checked_sub(1))
            .ok_or(ErrorKind::InvalidInput)?;
        let (name, start, size) = self.slots.get(index).ok_or(ErrorKind::NotFound)?;
        if format == Format::Raw {
            let count = (*size as u64).saturating_sub(offset).min(dst.len() as u64) as usize;
            if count == 0 {
                return Ok(0);
            }
            self.archive
                .lock()
                .map_err(|_| ErrorKind::Other)?
                .read_into(*start + offset, &mut dst[..count])?;
            return Ok(count);
        }
        self.cache.read(id, format, offset, dst, || {
            if *size > 64 * 1024 * 1024 {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut bytes = vec![0; *size];
            self.archive
                .lock()
                .map_err(|_| ErrorKind::Other)?
                .read_into(*start, &mut bytes)?;
            match format {
                Format::Utf8 if name.ends_with(".mes.bin") => crate::patch::transcript(&bytes),
                Format::Png if name.ends_with(".tex") => {
                    // Bound the raster before expanding a compressed texture.
                    let dims = bytes.get(36..40).ok_or(ErrorKind::InvalidData)?;
                    let w = u16::from_le_bytes([dims[0], dims[1]]);
                    let h = u16::from_le_bytes([dims[2], dims[3]]);
                    if u32::from(w) * u32::from(h) > 16 * 1024 * 1024 {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    let texture = crate::texture::Texture::read(&bytes)?;
                    vfs::png(texture.width.into(), texture.height.into(), &texture.pixels)
                }
                Format::Wav if bytes.starts_with(b"OggS") => crate::audio::export_wav(bytes),
                _ => vfs::convert(format, &bytes),
            }
        })
    }
}

#[test]
fn archive_vfs_reads_ranges_and_converts_without_runtime() {
    let dir = std::env::temp_dir().join(format!(
        "{}-vfs-{}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    let mut payload = b"Texture             ".to_vec();
    for word in [44u32, 0x4000, 0, 4, 0x10001] {
        payload.extend(word.to_le_bytes());
    }
    payload.extend([21, 8, 13, 255]);
    let mut pack = b"Filename            ".to_vec();
    pack.extend(34u32.to_le_bytes());
    pack.extend(4u32.to_le_bytes());
    pack.extend(b"A.tex\0");
    pack.resize(40, 0);
    pack.extend(b"Pack                ");
    for word in [36u32, 1, 80, payload.len() as u32] {
        pack.extend(word.to_le_bytes());
    }
    pack.resize(80, 0);
    pack.extend(&payload);
    let file = dir.join("texture.pck");
    let expected = &b"\x89PNG\r\n\x1a\n"[..];
    let format = Format::Png;

    std::fs::write(&file, &pack).unwrap();
    for source in [&dir, &file] {
        static TABLE: vfs::abi::VfsV1 = shinki_emu_sdk::vfs_table!(mount, mount_tree);
        // SAFETY: the table remains live throughout the fixture session.
        let mounted = unsafe { vfs::Browser::open(TABLE, source) }.unwrap();
        let entries = mounted.entries().unwrap();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            assert!(entry.formats.contains(&format));
            assert_eq!(entry.size, payload.len() as u64);
            let mut data = [0; 16];
            assert_eq!(
                mounted
                    .read(entry.id, Format::Raw, entry.size - 3, &mut data)
                    .unwrap(),
                3
            );
            assert_eq!(&data[..3], &payload[payload.len() - 3..]);
            assert_eq!(
                mounted
                    .read(entry.id, Format::Raw, entry.size, &mut data)
                    .unwrap(),
                0
            );
            let n = mounted.read(entry.id, format, 0, &mut data).unwrap();
            assert!(n >= expected.len());
            assert_eq!(&data[..expected.len()], expected);
            mounted.read(entry.id, format, 1, &mut data[..2]).unwrap();
            assert_eq!(&data[..2], &expected[1..3]);
        }
    }
    assert_eq!(std::fs::read(&file).unwrap(), pack);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
