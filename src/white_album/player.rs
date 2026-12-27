use super::{
    calendar::Destination,
    catalog::{Event, State},
    edition::Edition,
    extras::{Extras, Progress},
    options::{Options, DEFAULTS},
    scene::{Scene, SceneState},
    slots::{self, Selection, Slots},
    title::{Outcome, Title},
    toolbar::{Command, Toolbar},
    Scripts,
};
use crate::text::{Slot, Text};
use crate::{
    audio::Mixer,
    graphics::{Atlas, Font, W},
    invalid,
    movie::Movie,
    runtime::Action,
    vm::Cursor,
    Archive, Result, Token,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Error, ErrorKind},
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
struct System {
    progress: Progress,
    read: HashSet<u32>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Story {
    state: State,
    event: usize,
    #[serde(default)]
    place: Option<u32>,
    #[serde(default)]
    topics: Vec<usize>,
    #[serde(default)]
    panel: Option<usize>,
    main: Cursor,
    sub: Option<Cursor>,
    choices: Vec<String>,
    selected: usize,
    waiting: bool,
    #[serde(default)]
    continuation: bool,
    #[serde(default)]
    revealed: usize,
    lines: Vec<String>,
    speaker: i32,
    voice: Option<i32>,
    music: Option<i32>,
    show_date: bool,
    history: Vec<Vec<String>>,
}
impl Story {
    fn append_message(&mut self, raw: &str) {
        let text = raw.strip_suffix("\\k").unwrap_or(raw);
        let mut chars = text.chars().peekable();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        let mut width: usize = self
            .lines
            .last()
            .unwrap()
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        let mut color = false;
        while let Some(c) = chars.next() {
            if c == '<' && chars.peek() == Some(&'c') {
                chars.next();
                chars.next();
                color = true;
                continue;
            }
            if c == '>' && color {
                color = false;
                continue;
            }
            let newline = c == '\\' && chars.peek() == Some(&'n');
            let size = if c.is_ascii() { 1 } else { 2 };
            if newline || width + size > 72 {
                self.lines.push(String::new());
                width = 0;
                if newline {
                    chars.next();
                    continue;
                }
            }
            self.lines.last_mut().unwrap().push(c);
            width += size;
        }
        self.continuation = raw.ends_with("\\k");
    }
}
#[derive(Serialize, Deserialize)]
pub(super) struct Save {
    version: u32,
    identity: String,
    story: Story,
    scene: SceneState,
    #[serde(default)]
    thumbnail: Vec<u8>,
}
impl Save {
    pub(super) fn preview(&self) -> (u32, &str) {
        (
            self.story.state.day,
            self.story.lines.first().map_or("", String::as_str),
        )
    }
    pub(super) fn thumbnail(&self) -> Option<&[u8]> {
        (self.thumbnail.len() == 240 * 135 * 3).then_some(self.thumbnail.as_slice())
    }
}
fn desktop_data() -> Option<PathBuf> {
    let env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        env("LOCALAPPDATA")
    } else if cfg!(target_vendor = "apple") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|p| p.join("ShinkiEMU"))
}
#[derive(PartialEq, Eq)]
enum Mode {
    Title,
    Story,
    Options,
    Backlog,
    Load,
    Save,
    Quit,
    System,
    Locations,
    Topics,
    Calendar,
    Extras,
}

// Only source text belongs in saves. Translations expire with the displayed page.
#[derive(Default)]
struct DisplayText {
    lines: Option<Vec<String>>,
    name: Option<String>,
    choices: Vec<Option<String>>,
}
impl DisplayText {
    fn replace(&mut self, slot: Slot, value: String) {
        match slot {
            Slot::Speaker => self.name = Some(value),
            Slot::Choice(i) => {
                if let Some(label) = self.choices.get_mut(i) {
                    *label = Some(value);
                }
            }
            Slot::Dialogue => {
                let mut lines = vec![String::new()];
                let mut width = 0;
                for ch in value.chars().filter(|&c| c != '\r') {
                    let size = if ch.is_ascii() { 1 } else { 2 };
                    if ch == '\n' || width + size > 72 {
                        lines.push(String::new());
                        width = 0;
                        if ch == '\n' {
                            continue;
                        }
                    }
                    lines.last_mut().unwrap().push(ch);
                    width += size;
                }
                self.lines = Some(lines);
            }
        }
    }
}

pub(crate) struct Player {
    fonts: crate::graphics::FontSet,
    text: Text,
    translated: DisplayText,
    text_changed: bool,
    pub discard_audio: bool,
    edition: Edition,
    index: HashMap<String, Range<usize>>,
    identity: String,
    mode: Mode,
    boot: Option<super::boot::Boot>,
    title: Title,
    scene: Scene,
    system: System,
    extras: Option<Extras>,
    story: Story,
    font_pack: Archive,
    font: Option<Font>,
    ui: Atlas,
    options: Option<Options>,
    values: [i32; 24],
    movie: Option<Movie>,
    storage: Option<PathBuf>,
    quick: Option<Save>,
    slots: Option<Slots>,
    preview: Vec<u8>,
    map: Option<Atlas>,
    pub finished: bool,
    overlay_row: usize,
    from_title: bool,
    auto: bool,
    skip: bool,
    high_skip: bool,
    toolbar: Toolbar,
    guide: Atlas,
    auto_wait: u32,
    reveal: u32,
    locations: Vec<Destination>,
    calendar: Option<Atlas>,
    card_ticks: u32,
}
impl Player {
    pub fn open(
        root: &Path,
        edition: Edition,
        data: Option<&Path>,
        settings: crate::config::Settings,
        text: Text,
    ) -> Result<Self> {
        let identity = edition.identity();
        let storage = data
            .map(Path::to_owned)
            .or_else(desktop_data)
            .map(|d| d.join("aquaplus-sdat").join(&identity));
        let system = match storage.as_ref().map(|d| fs::read(d.join("system.json"))) {
            Some(Ok(bytes)) => serde_json::from_slice(&bytes).map_err(Error::other)?,
            Some(Err(e)) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => System::default(),
        };
        let quick = match storage.as_ref().map(|d| fs::read(d.join("quick.json"))) {
            Some(Ok(bytes)) => serde_json::from_slice::<Save>(&bytes)
                .ok()
                .filter(|s| s.version == 1 && s.identity == identity),
            Some(Err(e)) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => None,
        };
        let mut values = match storage.as_ref().map(|p| fs::read(p.join("settings.json"))) {
            Some(Ok(bytes)) => serde_json::from_slice(&bytes).map_err(Error::other)?,
            Some(Err(e)) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => DEFAULTS,
        };
        let (speeds, rest) = values.split_at_mut(2);
        for (value, configured) in speeds
            .iter_mut()
            .zip(settings.speeds)
            .chain(rest[2..5].iter_mut().zip(settings.volumes))
        {
            if let Some(n) = configured {
                *value = n;
            }
        }
        let scripts = Scripts::open(&edition.scripts)?;
        let mut index = HashMap::new();
        for (key, code) in scripts.entries {
            let start = code.as_ptr() as usize - edition.scripts.as_ptr() as usize;
            index.insert(
                std::str::from_utf8(key).map_err(|_| invalid())?.to_owned(),
                start..start + code.len(),
            );
        }
        let title = Title::open(&edition.dir)?;
        let scene = Scene::open(root, edition.calendar.tint)?;
        let font_pack = Archive::open(&edition.dir.join("Font.pck"))?;
        let ui = Atlas::load(&fs::read(edition.dir.join("GameParts.tex"))?)?;
        Ok(Self {
            fonts: settings.fonts,
            text,
            translated: Default::default(),
            text_changed: false,
            discard_audio: false,
            high_skip: false,
            toolbar: Toolbar::open(&edition.dir)?,
            guide: Atlas::load(&fs::read(edition.dir.join("GuideParts.tex"))?)?,
            edition,
            index,
            identity,
            mode: Mode::Title,
            title,
            scene,
            system,
            extras: None,
            story: Story::default(),
            boot: None,
            font_pack,
            font: None,
            ui,
            options: None,
            values,
            movie: None,
            storage,
            quick,
            slots: None,
            preview: Vec::new(),
            map: None,
            finished: false,
            overlay_row: 0,
            from_title: true,
            auto: false,
            skip: false,
            auto_wait: 0,
            reveal: 0,
            locations: Vec::new(),
            calendar: None,
            card_ticks: 0,
        })
    }
    pub fn boot(&mut self, pixels: &mut [u8]) -> Result<()> {
        self.boot = Some(super::boot::Boot::open(&self.edition.dir, pixels)?);
        Ok(())
    }
    fn start(&mut self, pixels: &mut [u8], mixer: &mut Mixer) -> Result<()> {
        self.discard_audio = true;
        self.text.clear();
        self.translated = DisplayText::default();
        self.boot = None;
        self.mode = Mode::Title;
        self.movie = None;
        self.auto = false;
        self.skip = false;
        self.high_skip = false;
        self.toolbar.close();
        self.extras = None;
        self.title
            .set_available(self.quick.is_some(), self.system.progress.available());
        self.apply_audio(mixer);
        self.title.start(pixels, mixer)
    }
    pub fn movie_audio(&self) -> bool {
        self.boot.as_ref().is_some_and(|b| b.movie.is_some())
            || self.extras.as_ref().is_some_and(|e| e.movie.is_some())
            || self.movie.is_some()
    }

    pub fn audio(&mut self, mixer: &mut Mixer, stereo: &mut [f32]) {
        if let Some(movie) = self.boot.as_mut().and_then(|b| b.movie.as_mut()) {
            movie.audio(stereo);
        } else if let Some(movie) = self.extras.as_mut().and_then(|e| e.movie.as_mut()) {
            movie.audio(stereo);
        } else if let Some(movie) = &mut self.movie {
            movie.audio(stereo);
        } else {
            mixer.render(stereo);
        }
    }
    fn apply_audio(&self, mixer: &mut Mixer) {
        const GAIN: [f32; 17] = [
            0., 0.05, 0.10, 0.15, 0.20, 0.26, 0.32, 0.38, 0.44, 0.50, 0.57, 0.64, 0.71, 0.78, 0.85,
            0.92, 1.,
        ];
        for (gain, value) in mixer.levels.iter_mut().zip(&self.values[4..7]) {
            *gain = GAIN[(*value).clamp(0, 16) as usize];
        }
        mixer.playback.lock().unwrap().levels = mixer.levels;
    }
    fn event(&self, id: usize) -> Result<&Event> {
        let n = self.edition.events.len();
        if id < n {
            Ok(&self.edition.events[id])
        } else {
            self.edition.panels.get(id - n).ok_or_else(invalid)
        }
    }
    fn set_scene_context(&mut self, id: usize) -> Result<()> {
        let overrides = if id < self.edition.events.len() {
            &self
                .story
                .topics
                .iter()
                .filter_map(|&id| self.edition.panels.get(id - self.edition.events.len()))
                .flat_map(|e| e.overrides.iter().copied())
                .collect::<Vec<_>>()
        } else {
            &self
                .edition
                .panels
                .get(id - self.edition.events.len())
                .ok_or_else(invalid)?
                .overrides
        };
        self.scene
            .set_context(self.story.state.day, self.story.place, overrides);
        Ok(())
    }
    fn load_event(&mut self, id: usize) -> Result<()> {
        self.text_changed = true;
        let name = self.event(id)?.key.clone();
        if !self.index.contains_key(&name) {
            return Err(Error::new(ErrorKind::NotFound, name));
        }
        self.story.event = id;
        self.set_scene_context(id)?;
        self.story.main = Cursor::new(name);
        self.story.sub = None;
        self.story.waiting = false;
        self.story.selected = 0;
        self.story.choices.clear();
        self.story.lines.clear();
        self.story.voice = None;
        self.mode = Mode::Story;
        Ok(())
    }
    fn candidates(&self) -> impl Iterator<Item = (usize, &Event)> {
        self.edition
            .events
            .iter()
            .chain(&self.edition.panels)
            .enumerate()
    }
    fn visit(&mut self, destination: Destination, pixels: &[u8]) -> Result<()> {
        self.story.place = Some(destination.place);
        self.story.topics.clear();
        if destination.topic.is_none() {
            return self.load_event(destination.id);
        }
        let actor = destination.actor.ok_or_else(invalid)?;
        self.story.topics.extend(
            self.edition
                .calendar
                .panels(
                    &self.story.state,
                    &self.edition.panels,
                    self.edition.events.len(),
                )
                .into_iter()
                .filter(|d| d.actor == Some(actor) && d.place == destination.place)
                .map(|d| d.id),
        );
        if self.story.topics.is_empty() {
            return Err(invalid());
        }
        self.story.state.begin_conversation(actor);
        // Native location indices map to backgrounds, not script IDs.
        let bg = [16, 21, 13, 8, 10, 31, 12, 11, 18, 3, 3]
            .get(destination.place as usize)
            .copied()
            .ok_or_else(invalid)?;
        self.scene.command(22, &[200, bg, 0, 0], 0, 0, pixels)?;
        let digit = *b"012345867".get(actor).ok_or_else(invalid)?;
        let intro = self.edition.events.iter().position(|e| {
            let key = e.key.as_bytes();
            key.len() >= 3
                && key[0] == b'P'
                && key[1] == digit
                && key[2] == b'9'
                && e.places.contains(&destination.place)
                && self.story.state.eligible(e, true)
        });
        if let Some(id) = intro {
            return self.load_event(id);
        }
        self.mode = Mode::Topics;
        self.overlay_row = 0;
        Ok(())
    }

    fn next_event(&mut self, pixels: &mut [u8], mixer: &mut Mixer) -> Result<()> {
        let id = self.story.event;
        let event = if id < self.edition.events.len() {
            &self.edition.events[id]
        } else {
            self.edition
                .panels
                .get(id - self.edition.events.len())
                .ok_or_else(invalid)?
        };
        let transition = event.transition;
        let period = self.story.state.period;
        self.story.state.finish(event);
        self.system.progress.completed.insert(event.key.clone());
        if transition == 4 {
            self.system.progress.finish(&self.story.state);
        }
        if self.storage.is_some() {
            self.persist("system.json", &self.system)?;
        }
        let next = if event.choices.is_empty() {
            &event.next
        } else {
            event.choices.get(self.story.selected).ok_or_else(invalid)?
        };
        let direct = next.iter().find_map(|name| {
            self.candidates()
                .find(|(_, e)| e.key == *name && self.story.state.eligible(e, true))
                .map(|(i, _)| i)
        });
        if let Some(id) = direct {
            return self.load_event(id);
        }
        if transition == 3 && !self.story.topics.is_empty() {
            self.mode = Mode::Topics;
            self.overlay_row = 0;
            self.story.lines.clear();
            return Ok(());
        }
        if let Some(panel) = self.story.panel.take() {
            let record = self.edition.panels.get(panel).ok_or_else(invalid)?;
            self.story.state.award_topic(record);
        }
        self.story.topics.clear();
        if transition == 4 || self.story.state.day >= 120 {
            return self.start(pixels, mixer);
        }
        if transition == 2 {
            return self.date_card(mixer);
        }
        self.story.state.period = match (period, transition) {
            (0, 0 | 5) => 1,
            (0 | 1, 1 | 5) => 2,
            (2, 1 | 5) => {
                self.story.state.set_day(self.story.state.day + 1, 0);
                return self.date_card(mixer);
            }
            (_, 0) => 0,
            _ => self.story.state.period,
        };
        self.select_phase(pixels, mixer)
    }
    fn date_card(&mut self, mixer: &mut Mixer) -> Result<()> {
        if self.story.state.day >= 120 {
            self.finished = true;
            return Ok(());
        }
        if self.calendar.is_none() {
            self.calendar = Some(Atlas::load(&fs::read(
                self.edition.dir.join("CalendarParts.tex"),
            )?)?);
        }
        self.mode = Mode::Calendar;
        self.story.place = None;
        self.card_ticks = if self.skip { 15 } else { 120 };
        mixer.stop_all();
        self.discard_audio = true;
        let name = match self.story.state.day.cmp(&53) {
            std::cmp::Ordering::Less => "SE_9614",
            std::cmp::Ordering::Equal => "SE_9616",
            std::cmp::Ordering::Greater => "SE_9617",
        };
        mixer.play_se(0, name, false)
    }
    fn select_phase(&mut self, pixels: &mut [u8], mixer: &mut Mixer) -> Result<()> {
        let events = &self.edition.events;
        let state = &mut self.story.state;
        if state.day >= 120 {
            return self.start(pixels, mixer);
        }
        if state.period == 0 {
            const ORDER: [u32; 9] = [1, 3, 2, 6, 4, 5, 0, 15, 14];
            if let Some((id, _)) = events
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    (!e.key.starts_with("S9") || e.key.starts_with("S93"))
                        && state.eligible(e, false)
                })
                .min_by_key(|(_, e)| {
                    (
                        e.kind,
                        ORDER
                            .iter()
                            .position(|&g| g == e.group)
                            .unwrap_or(ORDER.len()),
                    )
                })
            {
                return self.load_event(id);
            }
            state.period = 1;
        }
        if state.period == 1 {
            self.locations.clear();
            for (id, event) in events
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.key.starts_with("S9") && state.eligible(e, false))
            {
                for &place in &event.places {
                    self.locations.push(Destination {
                        id,
                        place,
                        actor: event.actors.first().copied().map(|v| v as usize),
                        topic: None,
                    });
                }
            }
            self.locations.extend(self.edition.calendar.panels(
                state,
                &self.edition.panels,
                events.len(),
            ));
            self.locations.sort_by_key(|d| (d.place, d.actor, d.topic));
            self.locations.dedup_by(|a, b| {
                a.topic.is_some() && b.topic.is_some() && a.place == b.place && a.actor == b.actor
            });
            if !self.locations.is_empty() {
                self.mode = Mode::Locations;
                self.overlay_row = 0;
                return Ok(());
            }
            state.period = 2;
        }
        if let Some((id, _)) = events
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (!e.key.starts_with("S9") || e.key.starts_with("S91")) && state.eligible(e, false)
            })
            .min_by_key(|(_, e)| e.kind)
        {
            return self.load_event(id);
        }
        state.set_day(state.day + 1, 0);
        self.date_card(mixer)
    }
    fn capture(&mut self, pixels: &[u8]) {
        self.preview.clear();
        self.preview.reserve(240 * 135 * 3);
        for row in pixels.as_chunks::<{ W * 4 }>().0.iter().step_by(8) {
            for p in row.as_chunks::<4>().0.iter().step_by(8) {
                self.preview.extend_from_slice(&p[..3]);
            }
        }
    }
    fn snapshot(&self) -> Save {
        Save {
            version: 1,
            identity: self.identity.clone(),
            story: self.story.clone(),
            scene: self.scene.state.clone(),
            thumbnail: self.preview.clone(),
        }
    }
    fn persist(&self, file: &str, value: &impl Serialize) -> Result<()> {
        let Some(dir) = &self.storage else {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "host data directory unavailable",
            ));
        };
        fs::create_dir_all(dir)?;
        let path = dir.join(file);
        let tmp = path.with_extension("new");
        fs::write(&tmp, serde_json::to_vec(value).map_err(Error::other)?)?;
        fs::rename(tmp, path)
    }
    fn restore(&mut self, save: Save, mixer: &mut Mixer, pixels: &mut [u8]) -> Result<()> {
        if save.version != 1
            || save.identity != self.identity
            || self.event(save.story.event)?.key != save.story.main.name
        {
            return Err(invalid());
        }
        for c in std::iter::once(&save.story.main).chain(save.story.sub.as_ref()) {
            if !self.index.get(&c.name).is_some_and(|r| c.offset <= r.len()) {
                return Err(invalid());
            }
        }
        self.preview = save.thumbnail;
        self.scene.restore(save.scene)?;
        self.story = save.story;
        self.text_changed = true;
        self.discard_audio = true;
        self.set_scene_context(self.story.event)?;
        self.mode = Mode::Story;
        self.movie = None;
        self.reveal = u32::MAX;
        mixer.stop_all();
        if let Some(n) = self.story.music {
            mixer.play_bgm(&format!("BGM_{n:03}"), true)?;
        }
        self.paint(pixels)
    }
    fn open_options(&mut self, pixels: &mut [u8]) -> Result<()> {
        let mut options = Options::open(&self.edition.dir)?;
        options.font.set_fonts(&self.fonts);
        options.values = self.values;
        options.draw(pixels)?;
        self.from_title = self.mode == Mode::Title;
        self.mode = Mode::Options;
        self.options = Some(options);
        Ok(())
    }
    fn outcome(&mut self, outcome: Outcome, pixels: &mut [u8], mixer: &mut Mixer) -> Result<bool> {
        match outcome {
            Outcome::Unchanged => return Ok(false),
            Outcome::Redraw => return Ok(true),
            Outcome::NewGame => {
                self.story = Story::default();
                for event in &self.edition.events {
                    if let Some(id) = event.clear_register() {
                        if self.system.progress.completed.contains(&event.key) {
                            self.story.state.registers.insert(id, 1);
                        }
                    }
                }
                if self.story.state.register(165) != 0 || self.story.state.register(166) != 0 {
                    self.story.state.registers.insert(189, 1);
                }
                self.scene.restore(SceneState::default())?;
                let id = self
                    .edition
                    .events
                    .iter()
                    .position(|e| e.kind == 1 && self.story.state.eligible(e, false))
                    .ok_or_else(invalid)?;
                self.load_event(id)?;
                mixer.stop_all();
            }
            Outcome::QuickLoad => {
                if let Some(save) = self.quick.take() {
                    self.restore(save, mixer, pixels)?;
                    self.quick = Some(self.snapshot());
                } else {
                    return Err(invalid());
                }
            }
            Outcome::Options => {
                self.open_options(pixels)?;
                return Ok(true);
            }
            Outcome::Extras => {
                let mut extras = Extras::open(&self.edition.dir, &self.system.progress)?;
                extras.fonts = self.fonts.clone();
                self.mode = Mode::Extras;
                extras.draw(pixels)?;
                self.extras = Some(extras);
                return Ok(true);
            }
            Outcome::Load | Outcome::Quit => {
                self.from_title = true;
                self.overlay_row = 0;
                self.mode = match outcome {
                    Outcome::Load => Mode::Load,
                    _ => Mode::Quit,
                };
            }
        }
        self.paint(pixels)?;
        Ok(true)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn background(&self) -> Option<crate::gpu::Background<'_>> {
        if self.mode == Mode::Story && self.movie.is_none() {
            self.scene.background()
        } else {
            None
        }
    }
    pub fn menu_enabled(&self, key: &str) -> bool {
        self.mode == Mode::Story && self.movie.is_none() && (key != "F9" || self.quick.is_some())
    }
    pub fn shortcut(&mut self, key: &str, pixels: &mut [u8], mixer: &mut Mixer) -> Result<bool> {
        if self.mode != Mode::Story || self.movie.is_some() {
            return Ok(false);
        }
        self.from_title = false;
        match key {
            "PageUp" => return self.input(Action::PageUp, pixels, mixer),
            "F5" => {
                self.capture(pixels);
                self.quick = Some(self.snapshot());
                self.persist("quick.json", self.quick.as_ref().unwrap())?;
            }
            "F9" => {
                if let Some(save) = self.quick.take() {
                    self.restore(save, mixer, pixels)?;
                    self.quick = Some(self.snapshot());
                }
            }
            "KeyS" => {
                self.capture(pixels);
                self.overlay_row = 0;
                self.mode = Mode::Save;
            }
            "KeyL" => {
                self.overlay_row = 0;
                self.mode = Mode::Load;
            }
            "KeyA" => {
                self.auto = !self.auto;
                self.skip = false;
                self.high_skip = false;
            }
            "ControlLeft" | "ControlRight" => {
                self.skip = !self.skip;
                self.high_skip = false;
                self.auto = false;
            }
            "KeyO" => {
                self.open_options(pixels)?;
                return Ok(true);
            }
            "KeyT" => {
                self.start(pixels, mixer)?;
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.paint(pixels)?;
        Ok(true)
    }
    fn resume(&mut self, pixels: &mut [u8], mixer: &mut Mixer) -> Result<()> {
        if self.from_title {
            self.start(pixels, mixer)
        } else {
            self.mode = Mode::Story;
            self.paint(pixels)
        }
    }
    pub fn input(&mut self, action: Action, pixels: &mut [u8], mixer: &mut Mixer) -> Result<bool> {
        if let Some(extras) = &mut self.extras {
            if extras.input(action, pixels, mixer)? {
                self.start(pixels, mixer)?;
            }
            return Ok(true);
        }
        if let Some(boot) = &mut self.boot {
            if action == Action::Back {
                self.start(pixels, mixer)?;
            } else if matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                if boot.next(pixels)? {
                    self.start(pixels, mixer)?;
                }
            } else {
                return Ok(false);
            }
            return Ok(true);
        }
        if self.movie.is_some() {
            if matches!(
                action,
                Action::Back | Action::Confirm | Action::Pointer(_, _, true)
            ) {
                self.movie = None;
                self.discard_audio = true;
                self.paint(pixels)?;
                return Ok(true);
            }
            return Ok(false);
        }
        if self.mode == Mode::Calendar {
            if matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                self.card_ticks = 0;
            }
            return Ok(false);
        }
        if self.mode == Mode::Title {
            let result = self.title.input(action, pixels, mixer)?;
            return self.outcome(result, pixels, mixer);
        }
        if self.mode == Mode::Options {
            let options = self.options.as_mut().ok_or_else(invalid)?;
            let exit = options.input(action, pixels, mixer)?;
            self.values = options.values;
            self.apply_audio(mixer);
            if exit {
                if self.storage.is_some() {
                    self.persist("settings.json", &self.values)?;
                }
                self.options = None;
                self.resume(pixels, mixer)?;
            }
            return Ok(true);
        }
        if self.mode != Mode::Story {
            let action = if matches!(self.mode, Mode::Load | Mode::Save) {
                match slots::select(self.overlay_row, action) {
                    Selection::Ignore => return Ok(false),
                    Selection::Move(i) => {
                        self.overlay_row = i;
                        self.paint(pixels)?;
                        return Ok(true);
                    }
                    Selection::Choose(i) => {
                        self.overlay_row = i;
                        Action::Confirm
                    }
                    Selection::Cancel => Action::Back,
                }
            } else {
                action
            };
            let count = match self.mode {
                Mode::Load | Mode::Save => 100,
                Mode::Locations => self.locations.len(),
                Mode::Topics => self.story.topics.len(),
                Mode::Backlog => self.story.history.len().max(1),
                Mode::Quit => 2,
                Mode::System => 4,
                _ => return Err(invalid()),
            };
            match action {
                Action::Back if matches!(self.mode, Mode::Locations | Mode::Topics) => {
                    return Ok(false)
                }
                Action::Back => {
                    self.resume(pixels, mixer)?;
                    return Ok(true);
                }
                Action::Left | Action::Right if self.mode == Mode::Locations => {
                    let page = self.overlay_row / 10;
                    let pages = count.div_ceil(10);
                    self.overlay_row =
                        10 * ((page + if action == Action::Left { pages - 1 } else { 1 }) % pages);
                }
                Action::Up | Action::PageUp => {
                    self.overlay_row = (self.overlay_row + count - 1) % count
                }
                Action::Down | Action::PageDown => {
                    self.overlay_row = (self.overlay_row + 1) % count
                }
                Action::Pointer(_, y, _) if (180..880).contains(&y) => {
                    self.overlay_row = ((y - 180) / 70) as usize + (self.overlay_row / 10) * 10;
                    if self.overlay_row >= count {
                        self.overlay_row = count - 1;
                    }
                }
                Action::Confirm => (),
                _ => return Ok(false),
            }
            if matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                let slot = format!("slot-{}.json", self.overlay_row);
                match self.mode {
                    Mode::Save => {
                        self.persist(&slot, &self.snapshot())?;
                        self.mode = Mode::Story;
                    }
                    Mode::Load => {
                        if let Some(dir) = &self.storage {
                            let path = dir.join(slot);
                            if path.is_file() {
                                let save = serde_json::from_slice(&fs::read(path)?)
                                    .map_err(Error::other)?;
                                self.restore(save, mixer, pixels)?;
                            }
                        }
                    }
                    Mode::Locations => self.visit(self.locations[self.overlay_row], pixels)?,
                    Mode::Topics => {
                        let id = self.story.topics[self.overlay_row];
                        self.story.panel = Some(
                            id.checked_sub(self.edition.events.len())
                                .ok_or_else(invalid)?,
                        );
                        self.story.topics.clear();
                        self.load_event(id)?;
                    }
                    Mode::Backlog => self.mode = Mode::Story,
                    Mode::System => {
                        let key = ["KeyS", "KeyL", "KeyO", "KeyT"][self.overlay_row];
                        self.mode = Mode::Story;
                        self.paint(pixels)?;
                        return self.shortcut(key, pixels, mixer);
                    }
                    Mode::Quit => {
                        if self.overlay_row == 1 {
                            self.finished = true;
                        } else {
                            self.resume(pixels, mixer)?;
                            return Ok(true);
                        }
                    }
                    _ => return Err(invalid()),
                }
            }
            self.paint(pixels)?;
            return Ok(true);
        }
        match self.toolbar.input(action) {
            Command::None => (),
            Command::Redraw => {
                self.paint(pixels)?;
                return Ok(true);
            }
            Command::Activate(id) => {
                self.paint(pixels)?;
                if !self.story.choices.is_empty() && matches!(id, 0..=2 | 5) {
                    return Ok(true);
                }
                match id {
                    0 => return self.shortcut("ControlLeft", pixels, mixer),
                    1 => return self.shortcut("KeyA", pixels, mixer),
                    2 => {
                        self.high_skip = !self.high_skip;
                        self.skip = self.high_skip;
                        self.auto = false;
                    }
                    3 => return self.shortcut("KeyS", pixels, mixer),
                    4 => return self.shortcut("KeyL", pixels, mixer),
                    5 => return self.input(Action::PageUp, pixels, mixer),
                    6 => return self.shortcut("KeyO", pixels, mixer),
                    7 => {
                        self.from_title = false;
                        self.overlay_row = 0;
                        self.mode = Mode::System;
                    }
                    _ => return Err(invalid()),
                }
                self.paint(pixels)?;
                return Ok(true);
            }
        }
        if action == Action::PageUp {
            self.from_title = false;
            self.mode = Mode::Backlog;
            self.overlay_row = self.story.history.len().saturating_sub(1);
            self.paint(pixels)?;
            return Ok(true);
        }
        if !self.story.choices.is_empty() {
            let n = self.story.choices.len();
            match action {
                Action::Up => self.story.selected = (self.story.selected + n - 1) % n,
                Action::Down => self.story.selected = (self.story.selected + 1) % n,
                Action::Pointer(_, y, _) if y >= 360 && y < 360 + n as i32 * 75 => {
                    self.story.selected = ((y - 360) / 75) as usize
                }
                Action::Confirm => (),
                _ => return Ok(false),
            }
            if !matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
                self.paint(pixels)?;
                return Ok(true);
            }
            self.story.choices.clear();
            self.text_changed = true;
        } else if !matches!(action, Action::Confirm | Action::Pointer(_, _, true)) {
            return Ok(false);
        }
        if self.story.waiting && self.visible() < self.text_len() {
            self.reveal = u32::MAX;
            self.paint(pixels)?;
            return Ok(true);
        }
        self.resume_text(mixer);
        Ok(false)
    }
    fn resume_text(&mut self, mixer: &mut Mixer) {
        if self.story.waiting {
            self.text_changed = true;
            self.story.waiting = false;
            if self.story.continuation {
                self.story.revealed = self.text_len();
                self.story.continuation = false;
            } else {
                self.story.revealed = 0;
                self.story.lines.clear();
            }
            if self.values[3] == 0 {
                mixer.stop_voice();
                self.scene.silence();
            }
        }
        self.story.main.delay = 0;
        self.reveal = 0;
    }
    fn update_text(&mut self) {
        if !self.text_changed || !self.text.enabled() {
            return;
        }
        self.text_changed = false;
        self.text.clear();
        self.translated = DisplayText::default();
        let cursor = &self.story.main;
        self.translated
            .choices
            .resize(self.story.choices.len(), None);
        let mut request = |slot, source: &str| {
            if let Some(value) = self.text.request(slot, &cursor.name, cursor.offset, source) {
                self.translated.replace(slot, value);
            }
        };
        if !self.story.lines.is_empty() {
            if let Some(name) = self
                .edition
                .calendar
                .speakers
                .get(self.story.speaker.trailing_zeros() as usize)
            {
                request(Slot::Speaker, name);
            }
            request(Slot::Dialogue, &self.story.lines.join("\n"));
        }
        for (i, label) in self.story.choices.iter().enumerate() {
            request(Slot::Choice(i), label);
        }
    }
    fn text_len(&self) -> usize {
        self.story.lines.iter().map(|l| l.chars().count()).sum()
    }
    fn visible(&self) -> usize {
        self.story.revealed.saturating_add(
            (self.reveal as f32 / (3.0 - self.values[0].clamp(0, 9) as f32 * 2.0 / 9.0)) as usize,
        )
    }
    fn paint(&mut self, pixels: &mut [u8]) -> Result<()> {
        if self.mode == Mode::Story {
            self.update_text();
        }
        if self.mode == Mode::Calendar {
            return self.edition.calendar.draw(
                self.calendar.as_ref().ok_or_else(invalid)?,
                &self.story.state,
                pixels,
            );
        }
        self.scene.draw(pixels);
        if self.mode == Mode::Story
            && self.story.lines.is_empty()
            && self.story.choices.is_empty()
            && !self.story.show_date
        {
            return self.toolbar.draw(pixels, None);
        }
        if self.font.is_none() {
            self.font = Some(Font::load(
                &mut self.font_pack,
                &["ch42px0.fnt", "ch42px1.fnt", "ch42px2.fnt"],
            )?);
            self.font.as_mut().unwrap().set_fonts(&self.fonts);
        }
        let font = self.font.as_ref().unwrap();
        if self.mode == Mode::Story {
            if self.story.show_date {
                let day = self.story.state.day;
                let (month, date) = match day {
                    0..=29 => (11, day + 1),
                    30..=60 => (12, day - 29),
                    61..=91 => (1, day - 60),
                    _ => (2, day - 91),
                };
                font.line(pixels, &format!("{month}/{date}"), 90, 48);
            }
            if self.auto {
                self.ui.draw(pixels, 130, 1740, 990)?;
            }
            if self.skip {
                self.ui.draw(pixels, 131, 1740, 990)?;
            }
            if !self.story.lines.is_empty() {
                if let Some(name) = self
                    .edition
                    .calendar
                    .speakers
                    .get(self.story.speaker.trailing_zeros() as usize)
                {
                    font.line(
                        pixels,
                        self.translated.name.as_deref().unwrap_or(name),
                        204,
                        746,
                    );
                }
                let mut remaining = self.visible();
                let lines = self.translated.lines.as_ref().unwrap_or(&self.story.lines);
                if self.translated.lines.is_some() && remaining >= self.text_len() {
                    remaining = usize::MAX;
                }
                for (row, line) in lines.iter().enumerate() {
                    let end = line
                        .char_indices()
                        .nth(remaining)
                        .map_or(line.len(), |(i, _)| i);
                    font.line(pixels, &line[..end], 204, 810 + row as i32 * 60);
                    remaining = remaining.saturating_sub(line.chars().count());
                }
            }
            for (i, label) in self.story.choices.iter().enumerate() {
                let y = 360 + i as i32 * 75;
                self.ui.draw(pixels, 92, 960, y + 37)?;
                let display = self
                    .translated
                    .choices
                    .get(i)
                    .and_then(Option::as_deref)
                    .unwrap_or(label);
                font.line(pixels, display, 680, y + 6);
                if i == self.story.selected {
                    font.line(pixels, ">", 620, y + 6);
                }
            }
            let active = if self.high_skip {
                Some(2)
            } else if self.auto {
                Some(1)
            } else if self.skip {
                Some(0)
            } else {
                None
            };
            self.toolbar.draw(pixels, active)?;
        } else {
            for p in pixels.as_chunks_mut::<4>().0 {
                for c in &mut p[..3] {
                    *c /= 3;
                }
            }
            if self.mode == Mode::Topics {
                self.guide.draw(pixels, 9, 960, 108)?;
                for (i, &id) in self.story.topics.iter().enumerate() {
                    let topic = self.event(id)?.kind as usize;
                    let y = 215 + i as i32 * 70;
                    let selected = i == self.overlay_row;
                    if selected {
                        self.ui.draw(pixels, 92, 960, y)?;
                    }
                    self.ui.draw(
                        pixels,
                        if selected { 69 + topic } else { 64 + topic },
                        960,
                        y,
                    )?;
                }
                return Ok(());
            }
            if self.mode == Mode::System {
                for row in 0..4 {
                    let y = 215 + 70 * row as i32;
                    if self.overlay_row == row {
                        self.ui.draw(pixels, 92, 960, y)?;
                    }
                    self.guide.draw(pixels, 3 + row, 960, y)?;
                }
                self.guide.draw(pixels, 7, 960, 540)?;
                return Ok(());
            }
            if matches!(self.mode, Mode::Save | Mode::Load) {
                if self.slots.is_none() {
                    self.slots = Some(Slots::open(&self.edition.dir, self.storage.clone())?);
                }
                return self.slots.as_ref().unwrap().draw(
                    pixels,
                    font,
                    self.overlay_row,
                    self.mode == Mode::Save,
                );
            }
            if self.mode == Mode::Locations {
                if self.map.is_none() {
                    self.map = Some(Atlas::load(&fs::read(
                        self.edition.dir.join("MoveSelectParts.tex"),
                    )?)?);
                }
                let map = self.map.as_ref().unwrap();
                let base = self.overlay_row / 10 * 10;
                for (row, destination) in self.locations.iter().skip(base).take(10).enumerate() {
                    let selected = base + row == self.overlay_row;
                    let place = destination.place.min(10) as usize;
                    let y = 215 + row as i32 * 70;
                    map.draw(pixels, 28 + place + if selected { 11 } else { 0 }, 460, y)?;
                    if let Some(actor) = destination.actor.filter(|&a| a < 9) {
                        map.draw(pixels, 75 + actor, 620, y)?;
                    }
                    if destination.topic.is_some() {
                        map.draw(pixels, 65, 730, y)?;
                    }
                    if selected {
                        map.draw(pixels, 22 + place.min(5), 1320, 540)?;
                        map.draw(pixels, 66, 300, y)?;
                    }
                }
                return Ok(());
            }
            let labels = match self.mode {
                Mode::Quit => vec!["CANCEL".into(), "QUIT".into()],
                Mode::Backlog => self.story.history.iter().map(|l| l.join("")).collect(),
                _ => Vec::new(),
            };
            let base = self.overlay_row / 10 * 10;
            for (i, label) in labels.iter().skip(base).take(10).enumerate() {
                let y = 180 + i as i32 * 70;
                font.line(pixels, label, 260, y);
                if base + i == self.overlay_row {
                    font.line(pixels, ">", 200, y);
                }
            }
        }
        Ok(())
    }
    pub fn advance(&mut self, frames: u32, pixels: &mut [u8], mixer: &mut Mixer) -> Result<bool> {
        let mut translated = false;
        while let Some((slot, value)) = self.text.poll() {
            self.translated.replace(slot, value);
            translated = true;
        }
        if let Some(extras) = &mut self.extras {
            extras.update_audio(mixer)?;
            return extras.advance(frames, pixels);
        }
        if let Some(boot) = &mut self.boot {
            let (dirty, done) = boot.advance(frames, pixels)?;
            if done {
                self.start(pixels, mixer)?;
            }
            return Ok(dirty);
        }
        if self.mode == Mode::Calendar {
            self.card_ticks = self.card_ticks.saturating_sub(frames);
            if self.card_ticks > 0 {
                return Ok(false);
            }
            self.select_phase(pixels, mixer)?;
            if self.mode != Mode::Title {
                self.paint(pixels)?;
            }
            return Ok(true);
        }
        if let Some(movie) = &mut self.movie {
            if movie.advance(frames, pixels)? {
                self.movie = None;
                self.paint(pixels)?;
            }
            return Ok(true);
        }
        if self.mode == Mode::Title {
            let dirty = self.title.advance(frames, pixels)?;
            let action = self.title.take_outcome();
            return Ok(self.outcome(action, pixels, mixer)? || dirty);
        }
        if let Some(options) = &mut self.options {
            return options.advance(frames, pixels);
        }
        if self.mode != Mode::Story {
            return Ok(false);
        }
        let mut dirty = self.scene.tick(frames) || translated;
        if let Some(mut sub) = self.story.sub.take() {
            sub.tick(frames);
            let (changed, ended) = self.run(&mut sub, true, pixels, mixer)?;
            dirty |= changed;
            if !ended {
                self.story.sub = Some(sub);
            }
        }
        if self.story.waiting && self.story.choices.is_empty() {
            if self.visible() < self.text_len() {
                self.reveal = self.reveal.saturating_add(frames);
                dirty |= frames > 0;
            } else if self.skip || self.auto && !mixer.voice_playing() {
                self.auto_wait = self.auto_wait.saturating_sub(frames);
                if self.skip || self.auto_wait == 0 {
                    self.resume_text(mixer);
                }
            }
        }
        if !self.story.waiting {
            let mut cursor = std::mem::take(&mut self.story.main);
            cursor.tick(frames);
            let (changed, ended) = self.run(&mut cursor, false, pixels, mixer)?;
            dirty |= changed;
            self.story.main = cursor;
            if ended {
                self.next_event(pixels, mixer)?;
                dirty = true;
            }
        }
        if dirty && self.mode != Mode::Title && self.movie.is_none() {
            self.paint(pixels)?;
        }
        Ok(dirty)
    }
    fn run(
        &mut self,
        cursor: &mut Cursor,
        sub: bool,
        pixels: &mut [u8],
        mixer: &mut Mixer,
    ) -> Result<(bool, bool)> {
        let range = self.index.get(&cursor.name).ok_or_else(invalid)?.clone();
        let code = &self.edition.scripts[range];
        let mut dirty = false;
        let mut budget = code.len() + 1;
        while cursor.delay == 0 && (sub || !self.story.waiting) {
            if budget == 0 {
                return Err(invalid());
            }
            budget -= 1;
            let Some(op) = cursor.fetch(code)? else {
                return Ok((dirty, true));
            };
            let symbol = match &op.command {
                Token::Text {
                    line, field, id, ..
                } => {
                    if !self.high_skip && !self.system.read.contains(id) && self.values[2] == 0 {
                        self.skip = false;
                    }
                    self.system.read.insert(*id);
                    let mask = self.story.voice.take().unwrap_or(self.story.speaker) & 0x3fff;
                    if mask >= 2
                        && self
                            .values
                            .get(7 + mask.trailing_zeros() as usize)
                            .copied()
                            .unwrap_or(0)
                            == 0
                    {
                        let number = *line as u32 * 10 + *field as u32;
                        let voice = format!("{}_{number:04}_{mask:05}", cursor.name);
                        match mixer.play_voice(&voice) {
                            Ok(()) => self.scene.speak(mask, &voice)?,
                            Err(e) if e.kind() == ErrorKind::NotFound => self.scene.silence(),
                            Err(e) => return Err(e),
                        }
                    }
                    self.story.append_message(op.command.text()?);
                    self.text_changed = true;
                    if self.story.continuation {
                        self.story.waiting = true;
                        self.reveal = if self.skip { u32::MAX } else { 1 };
                        self.auto_wait = (301 - 30 * self.values[1].clamp(0, 9)) as u32;
                    }
                    dirty = true;
                    continue;
                }
                Token::Integer(_) | Token::Symbol(7) => continue,
                Token::Symbol(tag) => *tag,
            };
            let mut params = [0; 16];
            if op.args.len() > params.len() {
                return Err(invalid());
            }
            for (slot, token) in params.iter_mut().zip(&op.args) {
                if let Token::Integer(v) = token {
                    *slot = *v;
                }
            }
            let args = &params[..op.args.len()];
            let get = |i: usize, default: i32| args.get(i).copied().unwrap_or(default);
            if cursor.control(symbol, args)? {
                if self.high_skip && !sub {
                    cursor.delay = 0;
                }
                continue;
            }
            let text = || op.args.first().ok_or_else(invalid)?.text();
            match symbol {
                18 => return Ok((dirty, true)),
                21..=24 | 26..=33 | 44 | 45 | 50..=57 => {
                    if symbol == 32 && args.get(4) == Some(&3) {
                        self.scene.prepare_portrait(
                            &code[cursor.offset..],
                            cursor.time,
                            cursor.light,
                        )?;
                    }
                    if symbol == 24 {
                        self.system.progress.images.insert(format!(
                            "v{:04}{}.tex",
                            get(1, 0),
                            get(2, 0)
                        ));
                    }
                    self.scene
                        .command(symbol, args, cursor.time, cursor.light, pixels)?;
                    dirty = true;
                }
                34 | 35 => {
                    self.story.lines.clear();
                    self.text_changed = true;
                    self.story.revealed = 0;
                    self.story.continuation = false;
                    self.story.speaker = get(0, 0);
                    self.reveal = 0;
                    dirty = true;
                }
                36 => {
                    let id = get(0, 0);
                    mixer.play_bgm(&format!("BGM_{id:03}"), true)?;
                    self.story.music = Some(id);
                    self.system.progress.music.insert(id);
                    if get(2, 0) > 0 {
                        mixer.gain(None, 0, 0, false);
                    }
                    mixer.gain(None, get(3, 255), get(2, 0) as u32, false);
                }
                37 => {
                    mixer.gain(None, 0, get(0, 0) as u32, true);
                    self.story.music = None;
                }
                38 => mixer.gain(None, get(0, 255), get(1, 0) as u32, false),
                39 => mixer.play_se(0, &format!("SE_{:04}", get(0, 0)), false)?,
                40 => {
                    let ch = get(0, 0) as u32;
                    mixer.play_se(ch, &format!("SE_{:04}", get(1, 0)), get(3, 0) != 0)?;
                    if get(2, 0) > 0 {
                        mixer.gain(Some(ch), 0, 0, false);
                    }
                    mixer.gain(Some(ch), get(4, 255), get(2, 0) as u32, false);
                }
                41 => mixer.gain(Some(get(0, 0) as u32), 0, get(1, 0) as u32, true),
                42 => mixer.gain(Some(get(0, 0) as u32), get(1, 255), get(2, 0) as u32, false),
                43 => self.story.voice = Some(get(0, -1)),
                46 | 47 => {
                    let period = match get(1, 5) {
                        1 => 1,
                        2 => 2,
                        5 => 0,
                        _ => return Err(invalid()),
                    };
                    let day = if symbol == 47 {
                        self.story.state.day.wrapping_add_signed(get(0, 0))
                    } else {
                        let (m, d) = text()?.split_once('/').ok_or_else(invalid)?;
                        let n = d.parse::<u32>().map_err(|_| invalid())?;
                        match m {
                            "11" => n - 1,
                            "12" => n + 29,
                            "1" => n + 60,
                            "2" => n + 91,
                            _ => return Err(invalid()),
                        }
                    };
                    self.story.state.set_day(day, period);
                    dirty = true;
                }
                49 => {
                    self.story.show_date = get(0, 0) != 0;
                    dirty = true;
                }
                58 => {
                    let key = text()?;
                    let dir = self.edition.dir.join("Movie");
                    let path = fs::read_dir(dir)?
                        .filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .find(|p| p.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(key)))
                        .ok_or(ErrorKind::NotFound)?;
                    self.movie = Some(Movie::open(&path)?);
                    self.system.progress.movies.insert(key.to_owned());
                    for p in pixels.as_chunks_mut::<4>().0 {
                        p.copy_from_slice(&[0, 0, 0, 255]);
                    }
                    return Ok((true, false));
                }
                59 => self.movie = None,
                60 => {
                    // Controller vibration is disabled without a negotiated haptics device.
                    continue;
                }
                61 => self.story.sub = Some(Cursor::new(text()?.to_owned())),
                62 => self.story.sub = None,
                65 => {
                    self.story.waiting = true;
                    self.reveal = if self.skip { u32::MAX } else { 1 };
                    self.auto_wait = (301 - 30 * self.values[1].clamp(0, 9)) as u32;
                    self.story.history.push(self.story.lines.clone());
                    if self.story.history.len() > 100 {
                        self.story.history.remove(0);
                    }
                    dirty = true;
                }
                66 => self
                    .story
                    .choices
                    .push(text()?.trim_matches('`').to_owned()),
                67 => {
                    if self.high_skip {
                        self.high_skip = false;
                        self.skip = false;
                    }
                    self.story.selected = 0;
                    self.story.waiting = !self.story.choices.is_empty();
                    self.text_changed = true;
                    dirty = true;
                }
                68 => {
                    let id = get(0, 0)
                        .trailing_zeros()
                        .checked_sub(1)
                        .ok_or_else(invalid)? as usize;
                    let value = self.story.state.registers.entry(id).or_default();
                    *value = value.saturating_add(get(1, 0)).max(0);
                }
                _ => {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        format!("{} byte {}: {symbol}", cursor.name, cursor.offset),
                    ))
                }
            }
        }
        if !sub && self.story.waiting && !self.skip && !self.high_skip {
            self.scene.prefetch(&code[cursor.offset..], cursor.time);
        }
        Ok((dirty, false))
    }
}

#[cfg(test)]
mod tests {
    use super::Story;

    #[test]
    fn inline_wait_and_line_break_are_distinct() {
        let mut story = Story::default();
        story.append_message("First\\k");
        assert!(story.continuation);
        story.append_message("\\n<c4Second>");
        assert!(!story.continuation);
        assert_eq!(story.lines, ["First", "Second"]);
    }
}
