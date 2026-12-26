use super::{
    calendar::Calendar,
    catalog::{parse, Event},
    Scripts,
};
use crate::{audio::Mixer, invalid, portrait::Portraits, Archive, Result};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub(crate) struct Edition {
    pub dir: PathBuf,
    pub scripts: Vec<u8>,
    pub(super) events: Vec<Event>,
    pub(super) panels: Vec<Event>,
    pub(super) calendar: Calendar,
}

impl Edition {
    pub fn mixer(root: &Path) -> Result<Mixer> {
        let data = root.join("Data");
        let pack = |name: &str| Archive::open(&data.join(name));
        Ok(Mixer::new(
            pack("BGM.pck")?,
            vec![pack("Game/Voice.pck")?, pack("SPVoice.pck")?],
            vec![pack("Game/SE.pck")?, pack("SystemSE.pck")?],
        ))
    }

    pub(super) fn portraits(root: &Path) -> Result<Portraits> {
        let game = root.join("Data/Game");
        Portraits::new(
            Archive::open(&game.join("MP/C.pck"))?,
            &fs::read(game.join("MP/AnimeTable.bin"))?,
            Archive::open(&game.join("LipSync.pck"))?,
        )
    }

    pub fn load(root: &Path) -> Result<Self> {
        let game = root.join("Data/Game");
        let mut dirs = Vec::new();
        for entry in fs::read_dir(&game)? {
            let dir = entry?.path();
            if dir.join("Script.sdat").is_file()
                && dir.join("TitleParts.tex").is_file()
                && dir.join("Font.pck").is_file()
            {
                dirs.push(dir);
            }
        }
        dirs.sort();
        let dir = dirs.into_iter().next().ok_or(ErrorKind::NotFound)?;
        let scripts = fs::read(dir.join("Script.sdat"))?;
        let index = Scripts::open(&scripts)?;
        let events = parse(&fs::read(game.join("EventList.bin"))?, false)?;
        let panels = parse(&fs::read(game.join("PanelList.bin"))?, true)?;
        for list in [&events, &panels] {
            if !list
                .iter()
                .any(|e| e.enabled && index.lookup(e.key.as_bytes()).is_some())
            {
                return Err(invalid());
            }
        }
        Ok(Self {
            calendar: Calendar::open(root, &panels)?,
            dir,
            scripts,
            events,
            panels,
        })
    }
    pub fn identity(&self) -> String {
        let mut hash = 0xcbf29ce484222325u64;
        for &byte in &self.scripts {
            hash = (hash ^ byte as u64).wrapping_mul(0x100000001b3);
        }
        format!("aquaplus-sdat-{hash:016x}")
    }
}
