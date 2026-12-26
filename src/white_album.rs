mod boot;
mod calendar;
mod catalog;
pub(crate) mod edition;
mod extras;
mod options;
pub(crate) mod player;
mod scene;
mod slots;
mod title;
mod toolbar;
mod wardrobe;
use super::{invalid, Pack, Result};
use std::collections::HashMap;

pub struct Scripts<'a> {
    entries: HashMap<&'a [u8], &'a [u8]>,
    pub flags: &'a [u8],
}

impl<'a> Scripts<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self> {
        let pack = Pack::parse(data)?;
        let mut entries = HashMap::new();
        let mut flags = None;
        for entry in pack.entries() {
            let (name, bytes) = entry?;
            if name == b"Script.flag" {
                if flags.replace(bytes).is_some() {
                    return Err(invalid());
                }
            } else if let Some(key) = name.strip_suffix(b".mes.bin") {
                if entries.insert(key, bytes).is_some() {
                    return Err(invalid());
                }
            }
        }
        if entries.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            entries,
            flags: flags.ok_or_else(invalid)?,
        })
    }

    pub fn lookup(&self, path: &[u8]) -> Option<&'a [u8]> {
        let path = path.strip_prefix(b"/").unwrap_or(path);
        self.entries
            .get(path.strip_suffix(b".mes").unwrap_or(path))
            .copied()
    }
}
