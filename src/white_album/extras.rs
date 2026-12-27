use super::catalog::State;
use crate::{
    audio::Mixer,
    graphics::{Atlas, Font, Image, H, W},
    invalid,
    movie::Movie,
    portrait::Portraits,
    runtime::Action,
    Archive, Pack,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Progress {
    pub completed: HashSet<String>,
    pub music: HashSet<i32>,
    pub images: HashSet<String>,
    pub movies: HashSet<String>,
    cleared: bool,
    endings: u8,
}

impl Progress {
    // 4494C0 sets the title flag on a clear. 4597B0 separately checks all
    // seven heroine registers; seeing the opening or hearing title BGM is not a clear.
    pub fn finish(&mut self, state: &State) {
        self.cleared = true;
        for (bit, register) in [165, 166, 167, 168, 170, 171, 172].into_iter().enumerate() {
            if state.register(register) != 0 {
                self.endings |= 1 << bit;
            }
        }
    }

    pub fn available(&self) -> bool {
        self.cleared
    }
}

const CHARACTERS: [&str; 7] = [
    "Yuki", "Rina", "Haruka", "Misaki", "Mana", "Yayoi", "Sayoko",
];
const MOVIES: [&str; 4] = ["WA_op", "WA_song01", "WA_song02", "WA_ED"];

fn sprite(a: &Atlas, dst: &mut [u8], id: usize, x: i32, y: i32) -> io::Result<()> {
    let rect = *a.parts.get(id).ok_or_else(invalid)?;
    a.image.blit(dst, rect, x, y);
    Ok(())
}

fn cycle(index: usize, step: i32, len: usize) -> usize {
    (index as i32 + step).rem_euclid(len as i32) as usize
}

fn arrow(action: Action, left: i32, right: i32, y: i32) -> i32 {
    match action {
        Action::Left | Action::PageUp => -1,
        Action::Right | Action::PageDown => 1,
        Action::Pointer(x, py, true) if (py - y).abs() <= 64 => {
            if (x - left).abs() <= 64 {
                -1
            } else if (x - right).abs() <= 64 {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

pub(super) struct Extras {
    dir: PathBuf,
    progress: Progress,
    pub(super) fonts: crate::graphics::FontSet,
    row: usize,
    screen: Screen,
    pub movie: Option<Movie>,
}

enum Screen {
    Menu(Atlas),
    Album(Box<Album>),
    Replay(Replay),
    Music(Music),
    Voice(Box<Voice>),
}

impl Extras {
    pub fn open(dir: &Path, progress: &Progress) -> io::Result<Self> {
        if !progress.available() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            dir: dir.to_owned(),
            progress: progress.clone(),
            fonts: Default::default(),
            row: 0,
            screen: Screen::Menu(Atlas::load(&fs::read(dir.join("TitleParts.tex"))?)?),
            movie: None,
        })
    }

    fn rows(&self) -> &'static [usize] {
        if self.progress.endings == 0x7f {
            &[0, 1, 2, 3, 4]
        } else {
            &[0, 1, 2, 4]
        }
    }

    pub fn draw(&mut self, pixels: &mut [u8]) -> io::Result<()> {
        if pixels.len() != W * H * 4 {
            return Err(invalid());
        }
        if self.movie.is_some() {
            return Ok(());
        }
        match &self.screen {
            Screen::Menu(a) => {
                pixels.fill(255);
                sprite(a, pixels, 61, 768, 24)?;
                sprite(a, pixels, 62, 768, 132)?;
                sprite(a, pixels, 0, 96, 650)?;
                sprite(a, pixels, 3, 372, 842)?;
                for (pos, &id) in self.rows().iter().enumerate() {
                    let y = 156 + id as i32 * 72;
                    if pos == self.row {
                        sprite(a, pixels, 8, 216, y + 24)?;
                        sprite(a, pixels, 15 + id, [570, 558, 582, 534, 642][id], y + 24)?;
                    }
                    sprite(
                        a,
                        pixels,
                        35 + id * 3 + usize::from(pos == self.row),
                        204,
                        y,
                    )?;
                }
                Ok(())
            }
            Screen::Album(a) => a.draw(pixels),
            Screen::Replay(r) => r.draw(pixels),
            Screen::Music(m) => m.draw(pixels),
            Screen::Voice(v) => v.draw(pixels),
        }
    }

    pub fn input(
        &mut self,
        action: Action,
        pixels: &mut [u8],
        mixer: &mut Mixer,
    ) -> io::Result<bool> {
        if self.movie.is_some() {
            if matches!(
                action,
                Action::Back | Action::Confirm | Action::Pointer(_, _, true)
            ) {
                self.movie = None;
                self.draw(pixels)?;
            }
            return Ok(false);
        }
        let rows = self.rows();
        match &mut self.screen {
            Screen::Menu(_) => {
                let next = match action {
                    Action::Back => return Ok(true),
                    Action::Up => cycle(self.row, -1, rows.len()),
                    Action::Down => cycle(self.row, 1, rows.len()),
                    Action::Confirm => self.row,
                    Action::Pointer(x, y, _) if (204..=754).contains(&x) => {
                        let Some(i) = rows
                            .iter()
                            .position(|&id| (0..48).contains(&(y - 156 - id as i32 * 72)))
                        else {
                            return Ok(false);
                        };
                        i
                    }
                    _ => return Ok(false),
                };
                if self.row != next {
                    self.row = next;
                    mixer.play_se(0, "SE_9600", false)?;
                } else if matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                    let dir = &self.dir;
                    self.screen = match rows[next] {
                        0 => {
                            let mut album = Album::open(dir, &self.progress)?;
                            album.font.set_fonts(&self.fonts);
                            Screen::Album(Box::new(album))
                        }
                        1 => Screen::Replay(Replay::open(dir, &self.progress)?),
                        2 => Screen::Music(Music::open(dir, &self.progress)?),
                        3 => Screen::Voice(Box::new(Voice::open(dir, mixer)?)),
                        _ => return Ok(true),
                    };
                    mixer.play_se(0, "SE_9601", false)?;
                } else {
                    return Ok(false);
                }
            }
            Screen::Album(a) if a.full.is_some() => a.view(action),
            _ if action == Action::Back => {
                self.screen =
                    Screen::Menu(Atlas::load(&fs::read(self.dir.join("TitleParts.tex"))?)?);
                mixer.stop_voice();
                mixer.play_bgm("BGM_024", true)?;
                mixer.play_se(0, "SE_9615", false)?;
            }
            Screen::Album(a) => a.input(action, &self.progress)?,
            Screen::Replay(r) => {
                if let Some(movie) = r.input(action)? {
                    mixer.stop_bgm();
                    self.movie = Some(movie);
                }
            }
            Screen::Music(m) => m.input(action, mixer)?,
            Screen::Voice(v) => v.input(action, mixer)?,
        }
        self.draw(pixels)?;
        Ok(false)
    }

    pub fn advance(&mut self, frames: u32, pixels: &mut [u8]) -> io::Result<bool> {
        if let Some(movie) = &mut self.movie {
            if movie.advance(frames, pixels)? {
                self.movie = None;
                self.draw(pixels)?;
            }
            return Ok(true);
        }
        match &mut self.screen {
            Screen::Voice(v) => {
                if !v.portraits.advance(frames) {
                    return Ok(false);
                }
            }
            Screen::Music(m) if m.dirty => m.dirty = false,
            Screen::Replay(r) => r.advance(frames)?,
            _ => return Ok(false),
        }
        self.draw(pixels)?;
        Ok(true)
    }
}

type Cells = Vec<(String, Option<Image>)>;

struct Album {
    pack: Archive,
    backgrounds: Archive,
    ui: Atlas,
    art: Atlas,
    font: Font,
    groups: Vec<usize>,
    group: usize,
    cells: Cells,
    selected: usize,
    full: Option<Image>,
    x: i32,
    y: i32,
}

impl Album {
    fn open(dir: &Path, p: &Progress) -> io::Result<Self> {
        let mut pack = Archive::open(&dir.join("AlbumModeParts.pck"))?;
        // 476080: the first six albums share a gate; Sayoko has a separate pair.
        let done = |name: &str| p.completed.iter().any(|key| key.eq_ignore_ascii_case(name));
        let mut groups = Vec::new();
        if [
            "S10060", "S10058", "S20042", "S30070", "S40104", "S40103", "S50112", "S60059",
        ]
        .into_iter()
        .any(done)
        {
            groups.extend(0..6);
        }
        if done("S10058") || done("S20042") {
            groups.push(6);
        }
        if groups.is_empty() {
            groups.push(0);
        }
        let ui = Atlas::load(&pack.read("AlbumMode.tex")?)?;
        let font = Font::load(&mut Archive::open(&dir.join("Font.pck"))?, &["ch25px0.fnt"])?;
        let (art, cells) = Self::page(&mut pack, groups[0], p)?;
        Ok(Self {
            pack,
            backgrounds: Archive::open(&dir.parent().ok_or_else(invalid)?.join("BG.pck"))?,
            ui,
            art,
            font,
            groups,
            group: 0,
            cells,
            selected: 0,
            full: None,
            x: 0,
            y: 0,
        })
    }

    fn page(pack: &mut Archive, id: usize, p: &Progress) -> io::Result<(Atlas, Cells)> {
        let art = Atlas::load(&pack.read(&format!("AlbumMode{}.tex", CHARACTERS[id]))?)?;
        let data = pack.read("Thumbnail.pck")?;
        let mut cells = Vec::new();
        for item in Pack::parse(&data)?.entries() {
            let (name, texture) = item?;
            let Some(name) = name.strip_prefix(b"s") else {
                continue;
            };
            let Some(&digit) = name.get(1) else { continue };
            if digit != b'1' + id as u8 && !(digit == b'0' && id == 0) {
                continue;
            }
            let key = std::str::from_utf8(name).map_err(|_| invalid())?.to_owned();
            let thumbnail = if p.images.contains(&key) {
                Some(Image::load(texture)?)
            } else {
                None
            };
            cells.push((key, thumbnail));
        }
        if !(1..=20).contains(&cells.len()) {
            return Err(invalid());
        }
        Ok((art, cells))
    }

    fn center(i: usize) -> (i32, i32) {
        (272 + (i % 5) as i32 * 344, 278 + (i / 5) as i32 * 208)
    }

    fn draw(&self, dst: &mut [u8]) -> io::Result<()> {
        dst.fill(255);
        if let Some(image) = &self.full {
            image.blit(dst, image.whole(), -self.x, -self.y);
            return Ok(());
        }
        self.art.draw(dst, 0, 1320, 540)?;
        self.ui.draw(dst, 43, 170, 66)?;
        let seen = self
            .cells
            .iter()
            .filter(|(_, thumb)| thumb.is_some())
            .count();
        self.font
            .line(dst, &format!("{seen:02}/{:02}", self.cells.len()), 1650, 62);
        self.ui.draw(dst, self.groups[self.group], 960, 90)?;
        if self.groups.len() > 1 {
            self.ui.draw(dst, 8, 694, 84)?;
            self.ui.draw(dst, 10, 1226, 84)?;
        }
        for (i, (_, thumb)) in self.cells.iter().enumerate() {
            let (x, y) = Self::center(i);
            self.ui.draw(dst, 34, x, y)?;
            if let Some(img) = thumb {
                img.blit(dst, img.whole(), x - img.w as i32 / 2, y - img.h as i32 / 2);
            } else {
                self.ui.draw(dst, 42, x, y)?;
            }
            if i == self.selected {
                for dy in [-97, -96, -95, 94, 95, 96] {
                    let start = ((y + dy) as usize * W + (x - 162) as usize) * 4;
                    for pixel in dst[start..start + 324 * 4].as_chunks_mut::<4>().0 {
                        pixel.copy_from_slice(&[255, 92, 54, 255]);
                    }
                }
            }
        }
        Ok(())
    }

    fn input(&mut self, action: Action, p: &Progress) -> io::Result<()> {
        let n = self.cells.len();
        let step = match action {
            Action::Left => -1,
            Action::Right => 1,
            Action::Up => -5,
            Action::Down => 5,
            _ => 0,
        };
        if step != 0 {
            self.selected = cycle(self.selected, step, n);
            return Ok(());
        }
        let direction = arrow(action, 694, 1226, 84);
        if direction != 0 && self.groups.len() > 1 {
            let group = cycle(self.group, direction, self.groups.len());
            (self.art, self.cells) = Self::page(&mut self.pack, self.groups[group], p)?;
            self.group = group;
            self.selected = 0;
            return Ok(());
        }
        if let Action::Pointer(x, y, pressed) = action {
            let Some(i) = (0..n).find(|&i| {
                let (cx, cy) = Self::center(i);
                (x - cx).abs() <= 162 && (y - cy).abs() <= 96
            }) else {
                return Ok(());
            };
            self.selected = i;
            if !pressed {
                return Ok(());
            }
        } else if action != Action::Confirm {
            return Ok(());
        }
        let (key, thumb) = &self.cells[self.selected];
        if thumb.is_some() {
            self.full = Some(Image::load(&self.backgrounds.read(key)?)?);
            self.x = 0;
            self.y = 0;
        }
        Ok(())
    }

    fn view(&mut self, action: Action) {
        let Some(img) = &self.full else { return };
        match action {
            Action::Left => self.x -= 240,
            Action::Right => self.x += 240,
            Action::Up | Action::PageUp => self.y -= 270,
            Action::Down | Action::PageDown => self.y += 270,
            Action::Pointer(x, y, true) if img.h > H || img.w > W => {
                self.x = x * img.w.saturating_sub(W) as i32 / W as i32;
                self.y = y * img.h.saturating_sub(H) as i32 / H as i32;
            }
            Action::Back | Action::Confirm | Action::Pointer(_, _, true) => {
                self.full = None;
                return;
            }
            _ => return,
        }
        self.x = self.x.clamp(0, img.w.saturating_sub(W) as i32);
        self.y = self.y.clamp(0, img.h.saturating_sub(H) as i32);
    }
}

struct Replay {
    dir: PathBuf,
    ui: Atlas,
    unlocked: [bool; 4],
    selected: usize,
    preview: Movie,
    frame: Vec<u8>,
}

impl Replay {
    fn open(dir: &Path, p: &Progress) -> io::Result<Self> {
        let ui = Atlas::load(&fs::read(dir.join("MovieReplayParts.tex"))?)?;
        let dir = dir.join("Movie");
        let unlocked = MOVIES.map(|name| p.movies.iter().any(|key| key.eq_ignore_ascii_case(name)));
        let preview = Self::preview(&dir, &unlocked, 0)?;
        Ok(Self {
            dir,
            ui,
            unlocked,
            selected: 0,
            preview,
            frame: vec![0; 1024 * 576 * 4],
        })
    }

    fn preview(dir: &Path, unlocked: &[bool; 4], index: usize) -> io::Result<Movie> {
        // 47B8A0 uses the fifth thumbnail for every locked movie.
        let id = if unlocked[index] { index } else { 4 };
        Movie::open(&dir.join(format!("MovieThumbnail{id}.movie")))
    }

    fn advance(&mut self, frames: u32) -> io::Result<()> {
        if self.preview.advance(frames, &mut self.frame)? {
            self.preview = Self::preview(&self.dir, &self.unlocked, self.selected)?;
        }
        Ok(())
    }

    fn input(&mut self, action: Action) -> io::Result<Option<Movie>> {
        let step = match action {
            Action::Up => -1,
            Action::Down => 1,
            _ => arrow(action, 294, 1626, 540),
        };
        if step != 0 {
            let next = cycle(self.selected, step, MOVIES.len());
            self.preview = Self::preview(&self.dir, &self.unlocked, next)?;
            self.frame.fill(0);
            self.selected = next;
        } else if self.unlocked[self.selected]
            && matches!(
                action,
                Action::Confirm | Action::Pointer(448..=1471, 252..=827, true)
            )
        {
            let path = self.dir.join(format!("{}.movie", MOVIES[self.selected]));
            return Movie::open(&path).map(Some);
        }
        Ok(None)
    }

    fn draw(&self, dst: &mut [u8]) -> io::Result<()> {
        self.ui.draw(dst, 8, 960, 540)?;
        self.ui.draw(dst, 11, 282, 540)?;
        self.ui.draw(dst, 13, 1332, 540)?;
        self.ui.draw(dst, 15, 170, 66)?;
        self.ui.draw(dst, 4, 294, 540)?;
        self.ui.draw(dst, 5, 1626, 540)?;
        for (y, row) in self.frame.as_chunks::<{ 1024 * 4 }>().0.iter().enumerate() {
            let start = ((252 + y) * W + 448) * 4;
            dst[start..start + row.len()].copy_from_slice(row);
        }
        if self.unlocked[self.selected] {
            for i in 0..7 {
                self.ui.draw(dst, 19, 672 + 96 * i, 916)?;
            }
            self.ui.draw(dst, 18, 576, 916)?;
            self.ui.draw(dst, 20, 1344, 916)?;
            self.ui.draw(dst, self.selected, 960, 916)?;
        }
        Ok(())
    }
}

// 6105D8: music-mode order, localized title parts, optional subtitle and
// lyricist/composer/arranger/singer parts. Zero denotes an absent credit.
const TRACKS: [(i32, usize, usize, [usize; 4]); 28] = [
    (24, 31, 32, [0, 90, 90, 0]),
    (3, 33, 34, [96, 92, 92, 97]),
    (4, 35, 0, [0, 90, 90, 0]),
    (27, 36, 32, [0, 90, 93, 0]),
    (7, 37, 0, [0, 90, 93, 0]),
    (8, 38, 0, [0, 94, 92, 0]),
    (10, 39, 0, [0, 91, 92, 0]),
    (9, 40, 0, [0, 90, 93, 0]),
    (11, 41, 0, [0, 90, 93, 0]),
    (12, 42, 0, [0, 91, 92, 0]),
    (25, 43, 0, [0, 90, 90, 0]),
    (20, 44, 0, [0, 94, 93, 0]),
    (5, 45, 0, [0, 90, 93, 0]),
    (14, 46, 0, [0, 90, 93, 0]),
    (6, 47, 0, [0, 90, 93, 0]),
    (15, 48, 0, [0, 90, 93, 0]),
    (13, 49, 0, [0, 90, 93, 0]),
    (30, 50, 0, [99, 90, 93, 98]),
    (28, 51, 0, [96, 91, 92, 100]),
    (17, 52, 0, [0, 90, 93, 0]),
    (16, 36, 0, [0, 90, 93, 0]),
    (18, 53, 0, [0, 90, 93, 0]),
    (22, 54, 0, [0, 91, 92, 0]),
    (26, 55, 0, [0, 90, 90, 0]),
    (19, 56, 0, [0, 90, 93, 0]),
    (21, 31, 0, [0, 90, 92, 0]),
    (23, 57, 34, [95, 95, 95, 97]),
    (29, 58, 34, [96, 94, 93, 97]),
];

struct Music {
    ui: Atlas,
    unlocked: [bool; 28],
    selected: usize,
    playing: Option<usize>,
    paused: bool,
    mode: usize,
    dirty: bool,
}

impl Music {
    fn open(dir: &Path, p: &Progress) -> io::Result<Self> {
        Ok(Self {
            ui: Atlas::load(&fs::read(dir.join("MusicModeParts.tex"))?)?,
            unlocked: TRACKS.map(|(id, ..)| p.music.contains(&id)),
            selected: 0,
            playing: None,
            paused: false,
            mode: 0,
            dirty: false,
        })
    }

    fn play(&mut self, i: usize, mixer: &mut Mixer) -> io::Result<()> {
        mixer.play_bgm(&format!("BGM_{:03}", TRACKS[i].0), false)?;
        self.playing = Some(i);
        self.paused = false;
        Ok(())
    }

    fn update(&mut self, mixer: &mut Mixer) -> io::Result<()> {
        let Some(previous) = self.playing else {
            return Ok(());
        };
        if self.paused || mixer.bgm_playing() {
            return Ok(());
        }
        let next = match self.mode {
            1 => {
                use std::hash::{BuildHasher, RandomState};
                let candidates = (0..TRACKS.len()).filter(|&i| i != previous && self.unlocked[i]);
                let n = candidates.clone().count().max(1);
                let pick = RandomState::new().hash_one(previous) as usize % n;
                candidates.into_iter().nth(pick).or(Some(previous))
            }
            2 => Some(previous),
            _ => (previous + 1..TRACKS.len())
                .find(|&i| self.unlocked[i])
                .or_else(|| {
                    if self.mode == 3 {
                        self.unlocked.iter().position(|&v| v)
                    } else {
                        None
                    }
                }),
        };
        if let Some(i) = next {
            self.play(i, mixer)?;
        } else {
            self.playing = None;
        }
        self.dirty = true;
        Ok(())
    }

    fn input(&mut self, action: Action, mixer: &mut Mixer) -> io::Result<()> {
        match action {
            Action::Up => self.selected = cycle(self.selected, -1, TRACKS.len()),
            Action::Down => self.selected = cycle(self.selected, 1, TRACKS.len()),
            Action::Left | Action::Right => self.selected = (self.selected + 14) % TRACKS.len(),
            Action::PageUp => self.mode = cycle(self.mode, -1, 4),
            Action::PageDown | Action::Pointer(1460..=1790, 24..=106, true) => {
                self.mode = cycle(self.mode, 1, 4);
            }
            Action::Confirm | Action::Pointer(184..=1735, 126..=909, _) => {
                if let Action::Pointer(x, y, pressed) = action {
                    self.selected = usize::from(x >= 960) * 14 + (y as usize - 126) / 56;
                    if !pressed {
                        return Ok(());
                    }
                }
                if self.playing == Some(self.selected) {
                    self.paused = !self.paused;
                    mixer.pause_bgm(self.paused);
                } else if self.unlocked[self.selected] {
                    self.play(self.selected, mixer)?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn draw(&self, dst: &mut [u8]) -> io::Result<()> {
        let a = &self.ui;
        a.draw(dst, 0, 960, 540)?;
        a.draw(dst, 163, 170, 66)?;
        a.draw(dst, 101 + self.mode, 1625, 65)?;
        for (i, &(_, title, suffix, _)) in TRACKS.iter().enumerate() {
            let x = 240 + (i / 14) as i32 * 776;
            let y = 154 + (i % 14) as i32 * 56;
            if i == self.selected {
                a.draw(dst, 108, x - 65, y)?;
                for j in 0..18 {
                    a.draw(dst, 109, x - 29 + j * 36, y)?;
                }
                a.draw(dst, 110, x + 619, y)?;
            }
            a.draw(dst, i + 1, x, y)?;
            if !self.unlocked[i] {
                a.draw(dst, 117, x + 208, y)?;
                continue;
            }
            sprite(a, dst, title, x + 36, y - 18)?;
            if suffix != 0 {
                sprite(a, dst, suffix, x + 40 + a.parts[title].w as i32, y - 18)?;
            }
            if self.playing == Some(i) {
                a.draw(dst, if self.paused { 30 } else { 29 }, x + 552, y)?;
            }
        }
        if self.unlocked[self.selected] {
            for (slot, credit) in TRACKS[self.selected].3.into_iter().enumerate() {
                if credit != 0 {
                    let x = 130 + slot as i32 * 430;
                    sprite(a, dst, 86 + slot, x, 971)?;
                    sprite(a, dst, credit, x + 80, 971)?;
                }
            }
        }
        Ok(())
    }
}

impl Extras {
    pub fn update_audio(&mut self, mixer: &mut Mixer) -> io::Result<()> {
        if let Screen::Music(m) = &mut self.screen {
            m.update(mixer)?;
        }
        Ok(())
    }
}

struct Voice {
    pack: Archive,
    ui: Atlas,
    background: Atlas,
    portraits: Portraits,
    selected: usize,
}

impl Voice {
    fn open(dir: &Path, mixer: &mut Mixer) -> io::Result<Self> {
        let mut pack = Archive::open(&dir.join("VoiceMessageParts.pck"))?;
        let ui = Atlas::load(&pack.read("VoiceMessage.tex")?)?;
        let background = Atlas::load(&pack.read("VoiceMessageYuki.tex")?)?;
        let root = dir.ancestors().nth(3).ok_or_else(invalid)?;
        let mut voice = Self {
            pack,
            ui,
            background,
            portraits: super::edition::Edition::portraits(root)?,
            selected: 0,
        };
        voice.play(mixer)?;
        Ok(voice)
    }

    fn play(&mut self, mixer: &mut Mixer) -> io::Result<()> {
        // The seven models from MP/V.pck are byte-identical to their MP/C.pck
        // entries. 611164 selects poses; 611120 selects the initial expression.
        let code = [300, 303, 0, 21, 1000, 4, 100][self.selected];
        let pose = super::wardrobe::pose(&[2 << self.selected, code, 1, 0])?;
        self.portraits.show(0, pose, false, |_| {})?;
        mixer.play_voice(&format!("SPVOICE_{:02}.voice", self.selected))
    }

    fn input(&mut self, action: Action, mixer: &mut Mixer) -> io::Result<()> {
        let step = match action {
            Action::Up => -1,
            Action::Down => 1,
            _ => arrow(action, 240, 1680, 540),
        };
        if step != 0 {
            let i = cycle(self.selected, step, CHARACTERS.len());
            let name = format!("VoiceMessage{}.tex", CHARACTERS[i]);
            self.background = Atlas::load(&self.pack.read(&name)?)?;
            self.selected = i;
            self.play(mixer)?;
        } else if matches!(
            action,
            Action::Confirm | Action::Pointer(480..=1440, _, true)
        ) {
            self.play(mixer)?;
        }
        Ok(())
    }

    fn draw(&self, dst: &mut [u8]) -> io::Result<()> {
        dst.fill(255);
        self.background.draw(dst, 0, 960, 540)?;
        for i in 50..=52 {
            sprite(&self.ui, dst, i, 0, 756)?;
        }
        self.portraits.draw_full(dst);
        self.ui.draw(dst, 46, 170, 66)?;
        self.ui.draw(dst, self.selected, 420, 900)?;
        self.ui.draw(dst, 53 + self.selected, 1460, 900)?;
        self.ui.draw(dst, 8, 240, 540)?;
        self.ui.draw(dst, 10, 1680, 540)
    }
}
