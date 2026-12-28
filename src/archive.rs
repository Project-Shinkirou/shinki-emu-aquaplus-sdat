pub(crate) mod vfs;

use crate::{invalid, Pack};
use std::{
    collections::HashMap,
    fs::File,
    io::{ErrorKind, Read, Result, Seek, SeekFrom},
    path::Path,
};

pub struct Archive<F = File> {
    file: F,
    entries: HashMap<Vec<u8>, (u64, usize)>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Self::from_reader(file, len)
    }
}

impl<F: Read + Seek> Archive<F> {
    fn from_reader(mut file: F, len: u64) -> Result<Self> {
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
        let mut data = vec![0; size];
        self.read_into(start, &mut data)?;
        Ok(data)
    }

    fn read_into(&mut self, start: u64, data: &mut [u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(start))?;
        self.file.read_exact(data)
    }
}

// One speculative decode per archive. Never execute a script instruction or
// mutate game state here. Join before unloading the core, including on error.
pub(crate) struct Preload<K, T>(Option<(K, std::thread::JoinHandle<Result<T>>)>);

impl<K, T> Default for Preload<K, T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: PartialEq, T: Send + 'static> Preload<K, T> {
    pub fn start(
        &mut self,
        key: K,
        archive: &mut Archive,
        name: &str,
        decode: impl FnOnce(Vec<u8>) -> Result<T> + Send + 'static,
    ) {
        if let Some((current, worker)) = &self.0 {
            if current == &key || !worker.is_finished() {
                return;
            }
        }
        if !archive
            .entries
            .get(name.to_ascii_lowercase().as_bytes())
            .is_some_and(|(_, size)| *size <= 64 * 1024 * 1024)
        {
            return;
        }
        let Ok(bytes) = archive.read(name) else {
            return;
        };
        if let Some((_, finished)) = self.0.take() {
            let _ = finished.join();
        }
        if let Ok(worker) = std::thread::Builder::new()
            .name("sdat-decode".into())
            .spawn(move || decode(bytes))
        {
            self.0 = Some((key, worker));
        }
    }
    pub fn take(&mut self, key: &K) -> Option<T> {
        if &self.0.as_ref()?.0 != key {
            return None;
        }
        self.0.take()?.1.join().ok()?.ok()
    }
}

impl<K, T> Drop for Preload<K, T> {
    fn drop(&mut self) {
        if let Some((_, worker)) = self.0.take() {
            let _ = worker.join();
        }
    }
}
