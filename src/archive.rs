use crate::{invalid, Pack};
use std::{
    collections::HashMap,
    fs::File,
    io::{ErrorKind, Read, Result, Seek, SeekFrom},
    path::Path,
};

pub struct Archive {
    file: File,
    entries: HashMap<Vec<u8>, (u64, usize)>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut index = Vec::new();
        for expected in [b"Filename            ", b"Pack                "] {
            let mut header = [0; 24];
            file.read_exact(&mut header)?;
            if header[..20] != expected[..] {
                return Err(invalid());
            }
            let size = u32::from_le_bytes(header[20..].try_into().unwrap()) as usize;
            if !(24..=64 * 1024 * 1024).contains(&size) {
                return Err(invalid());
            }
            index.extend_from_slice(&header);
            let pos = index.len();
            index.resize(pos + size.next_multiple_of(8) - 24, 0);
            file.read_exact(&mut index[pos..])?;
        }
        let mut entries = HashMap::new();
        for item in Pack::parse(&index)?.index() {
            let (name, start, size) = item?;
            if start as u64 + size as u64 > len {
                return Err(invalid());
            }
            entries
                .entry(name.to_ascii_lowercase())
                .or_insert((start as u64, size));
        }
        Ok(Self { file, entries })
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let key = name.to_ascii_lowercase();
        let &(start, size) = self
            .entries
            .get(key.as_bytes())
            .ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, name.to_owned()))?;
        self.file.seek(SeekFrom::Start(start))?;
        let mut data = vec![0; size];
        self.file.read_exact(&mut data)?;
        Ok(data)
    }
}
