use super::Archive;
use shinki_emu_sdk::vfs::{self, Entry, Format, ReadCache, ReadOnlyVfs};
use std::{
    collections::HashSet,
    io::{self, ErrorKind, Read, Result, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

struct Browse<F> {
    archive: Mutex<Archive<F>>,
    slots: Vec<(String, u64, usize)>,
    cache: ReadCache,
}

pub(crate) fn mount(path: &Path) -> Result<Box<dyn ReadOnlyVfs>> {
    if path.is_file() {
        return vfs::mount_archives_recursive(path, &["pck", "sdat"], 5, |path| {
            let archive = Archive::open(path)?;
            browse(archive)
        });
    }
    let archives = vfs::mount_archives_recursive(path, &["pck", "sdat"], 5, |path| {
        let archive = Archive::open(path)?;
        browse(archive)
    })?;
    let loose = vfs::DirectoryVfs::new(path)?;
    overlay(archives, Loose::Native(loose))
}

pub(crate) fn mount_tree(tree: vfs::abi::FileTreeV1) -> Result<vfs::Vfs> {
    // SAFETY: VfsV1 keeps the borrowed host tree live until this mount closes.
    let tree = unsafe { vfs::FileTreeVfs::new(tree)? };
    let archives = tree.mount_archives_recursive(&["pck", "sdat"], 5, |_, reader| {
        let len = reader.len();
        let archive = Archive::from_reader(reader, len)?;
        browse(archive)
    })?;
    overlay(archives, Loose::Tree(tree))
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

fn decode(name: &str, format: Format, bytes: &[u8]) -> Result<Vec<u8>> {
    match format {
        Format::Utf8 if name.ends_with(".mes.bin") => crate::patch::transcript(bytes),
        Format::Png if name.ends_with(".tex") => {
            // Bound the raster before expanding a compressed texture.
            let dims = bytes.get(36..40).ok_or(ErrorKind::InvalidData)?;
            let w = u16::from_le_bytes([dims[0], dims[1]]);
            let h = u16::from_le_bytes([dims[2], dims[3]]);
            if u32::from(w) * u32::from(h) > 16 * 1024 * 1024 {
                return Err(ErrorKind::InvalidData.into());
            }
            let texture = crate::texture::Texture::read(bytes)?;
            vfs::png(texture.width.into(), texture.height.into(), &texture.pixels)
        }
        Format::Wav if bytes.starts_with(b"OggS") => crate::audio::export_wav(bytes.to_vec()),
        _ => vfs::convert(format, bytes),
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
            decode(name, format, &bytes)
        })
    }
}

enum Loose {
    Native(vfs::DirectoryVfs),
    Tree(vfs::FileTreeVfs),
}

impl Loose {
    fn entries(&self) -> Result<Vec<Entry>> {
        match self {
            Self::Native(vfs) => vfs.entries(),
            Self::Tree(vfs) => vfs.entries(),
        }
    }

    fn open(&self, path: &str) -> Result<vfs::VfsReader> {
        match self {
            Self::Native(vfs) => vfs.open(path).map(vfs::VfsReader::Native),
            Self::Tree(vfs) => vfs.open(path).map(vfs::VfsReader::Tree),
        }
    }
}

enum Source {
    Inner(u64),
    Loose(String),
}

struct Overlay {
    inner: vfs::Vfs,
    loose: Loose,
    entries: Vec<Entry>,
    sources: Vec<Source>,
    cache: ReadCache,
}

fn loose_path(relative: &str) -> Option<String> {
    let lower = relative.to_ascii_lowercase();
    if lower.starts_with(".shinki/")
        || lower.starts_with("save")
        || lower.starts_with("savedata")
        || lower.contains("/savedata/")
    {
        return None;
    }
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let extension = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    if matches!(
        extension,
        "tex" | "bin" | "movie" | "fnt" | "ogg" | "wav" | "png" | "jpg" | "jpeg" | "bmp" | "dat"
    ) {
        Some(format!("logical/{lower}"))
    } else {
        None
    }
}

fn overlay(inner: vfs::Vfs, loose: Loose) -> Result<vfs::Vfs> {
    let mut entries = Vec::new();
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for entry in inner.entries()? {
        if !seen.insert(entry.path.to_ascii_lowercase()) {
            continue;
        }
        entries.push(Entry {
            id: entries.len() as u64,
            path: entry.path,
            size: entry.size,
            formats: entry.formats,
        });
        sources.push(Source::Inner(entry.id));
    }
    for entry in loose.entries()? {
        let Some(path) = loose_path(&entry.path) else {
            continue;
        };
        if !seen.insert(path.to_ascii_lowercase()) {
            continue;
        }
        entries.push(Entry {
            id: entries.len() as u64,
            path: path.clone(),
            size: entry.size,
            formats: formats(&path),
        });
        sources.push(Source::Loose(entry.path));
    }
    Ok(Box::new(Overlay {
        inner,
        loose,
        entries,
        sources,
        cache: ReadCache::default(),
    }))
}

impl ReadOnlyVfs for Overlay {
    fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self.entries.clone())
    }

    fn index(&self) -> Result<std::borrow::Cow<'_, [Entry]>> {
        Ok(std::borrow::Cow::Borrowed(&self.entries))
    }

    fn read(&self, id: u64, format: Format, offset: u64, dst: &mut [u8]) -> Result<usize> {
        let row = usize::try_from(id).map_err(|_| ErrorKind::InvalidInput)?;
        let entry = self.entries.get(row).ok_or(ErrorKind::NotFound)?;
        if format != Format::Raw && !entry.formats.contains(&format) {
            return Err(ErrorKind::Unsupported.into());
        }
        match &self.sources[row] {
            Source::Inner(inner_id) => self.inner.read(*inner_id, format, offset, dst),
            Source::Loose(relative) => {
                if format == Format::Raw {
                    if offset >= entry.size {
                        return Ok(0);
                    }
                    let want = entry.size.saturating_sub(offset).min(dst.len() as u64) as usize;
                    let mut file = self.loose.open(relative)?;
                    file.seek(SeekFrom::Start(offset))?;
                    let mut read = 0;
                    while read < want {
                        let count = file.read(&mut dst[read..want])?;
                        if count == 0 {
                            break;
                        }
                        read += count;
                    }
                    if read == 0 {
                        return Err(ErrorKind::UnexpectedEof.into());
                    }
                    return Ok(read);
                }
                self.cache.read(id, format, offset, dst, || {
                    if entry.size > 64 * 1024 * 1024 {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    let mut bytes = vec![0; entry.size as usize];
                    self.loose.open(relative)?.read_exact(&mut bytes)?;
                    decode(relative, format, &bytes)
                })
            }
        }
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

#[test]
fn loose_resources_are_visible() {
    let dir = std::env::temp_dir().join(format!(
        "{}-loose-{}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join("Data/Movie")).unwrap();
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
    std::fs::write(dir.join("texture.pck"), pack).unwrap();
    std::fs::write(dir.join("Data/Movie/AP_logo.movie"), b"movie payload").unwrap();
    static TABLE: vfs::abi::VfsV1 = shinki_emu_sdk::vfs_table!(mount, mount_tree);
    // SAFETY: the table remains live throughout the fixture session.
    let mounted = unsafe { vfs::Browser::open(TABLE, &dir) }.unwrap();
    let entries = mounted.entries().unwrap();
    let movie = entries
        .iter()
        .find(|entry| entry.path == "logical/data/movie/ap_logo.movie")
        .unwrap();
    let mut data = [0; 13];
    assert_eq!(
        mounted.read(movie.id, Format::Raw, 0, &mut data).unwrap(),
        13
    );
    assert_eq!(&data, b"movie payload");
    std::fs::remove_dir_all(dir).unwrap();
}

#[allow(dead_code)]
fn _unused(_: io::Error) {}
