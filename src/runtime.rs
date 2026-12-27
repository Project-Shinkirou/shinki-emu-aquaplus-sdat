use crate::{
    audio::Mixer,
    graphics::{H, W},
    invalid,
    white_album::{edition::Edition, player::Player},
    Result,
};
use shinki_emu_abi as abi;
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Confirm,
    Back,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Pointer(i32, i32, bool),
}

pub(crate) struct Game {
    player: Player,
    mixer: Mixer,
    pixels: Vec<u8>,
    generation: u64,
    fraction: u128,
    buttons: u32,
}
impl Game {
    pub fn game_id(root: &Path) -> Result<String> {
        Ok(Edition::load(root)?.identity())
    }
    pub fn open(
        root: &Path,
        data: Option<&Path>,
        settings: crate::config::Settings,
        text: crate::text::Text,
    ) -> Result<Self> {
        let edition = Edition::load(root)?;
        let mixer = Edition::mixer(root)?;
        let mut pixels = vec![0; W * H * 4];
        let mut player = Player::open(root, edition, data, settings, text)?;
        player.boot(&mut pixels)?;
        Ok(Self {
            player,
            mixer,
            pixels,
            generation: 1,
            fraction: 0,
            buttons: 0,
        })
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn playback(&self) -> Option<std::sync::Arc<std::sync::Mutex<crate::audio::Playback>>> {
        (!self.player.movie_audio()).then(|| self.mixer.playback.clone())
    }

    pub fn audio(&mut self, stereo: &mut [f32]) {
        self.player.audio(&mut self.mixer, stereo)
    }
    pub fn finished(&self) -> bool {
        self.player.finished
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn background(&self) -> Option<crate::gpu::Background<'_>> {
        self.player.background()
    }
    pub fn discard_audio(&mut self) -> bool {
        std::mem::take(&mut self.player.discard_audio)
    }
    pub fn menu(&self) -> (bool, bool) {
        (
            self.player.menu_enabled("KeyS"),
            self.player.menu_enabled("F9"),
        )
    }
    pub fn shortcut(&mut self, key: &str) -> Result<()> {
        if self
            .player
            .shortcut(key, &mut self.pixels, &mut self.mixer)?
        {
            self.generation += 1;
        }
        Ok(())
    }
    pub fn clear_buttons(&mut self) {
        self.buttons = 0;
    }
    pub fn tick(&mut self, elapsed: Duration, input: &[abi::InputEvent]) -> Result<()> {
        self.fraction += elapsed.as_nanos() * 60;
        let frames = (self.fraction / 1_000_000_000).min(u32::MAX as u128) as u32;
        self.fraction %= 1_000_000_000;
        for e in input {
            let shortcut = if e.kind == abi::INPUT_KEY && e.pressed == 1 && e.repeat == 0 {
                unsafe { e.physical_key.text(32768) }.map_err(|_| invalid())?
            } else {
                ""
            };
            if self
                .player
                .shortcut(shortcut, &mut self.pixels, &mut self.mixer)?
            {
                self.generation += 1;
                continue;
            }
            let action = match e.kind {
                abi::INPUT_KEY if e.pressed == 1 && e.repeat == 0 => {
                    // The host bridge owns the key bytes for the duration of tick.
                    match shortcut {
                        "Enter" | "Space" | "NumpadEnter" => Action::Confirm,
                        "Escape" | "Backspace" => Action::Back,
                        "ArrowUp" => Action::Up,
                        "ArrowDown" => Action::Down,
                        "ArrowLeft" => Action::Left,
                        "ArrowRight" => Action::Right,
                        "PageUp" => Action::PageUp,
                        "PageDown" => Action::PageDown,
                        _ => continue,
                    }
                }
                abi::INPUT_POINTER_CANCEL => {
                    self.buttons &= !1u32.checked_shl(e.button).unwrap_or(0);
                    continue;
                }
                abi::INPUT_POINTER_BUTTON
                    if matches!(e.button, abi::BUTTON_PRIMARY | abi::BUTTON_SECONDARY) =>
                {
                    let mask = 1 << e.button;
                    if e.pressed == 1 {
                        self.buttons |= mask;
                        continue;
                    }
                    if self.buttons & mask == 0 {
                        continue;
                    }
                    self.buttons &= !mask;
                    if e.button == abi::BUTTON_PRIMARY {
                        Action::Pointer(e.x as i32, e.y as i32, true)
                    } else {
                        Action::Back
                    }
                }
                abi::INPUT_POINTER_MOVE => Action::Pointer(e.x as i32, e.y as i32, false),
                _ => continue,
            };
            if self
                .player
                .input(action, &mut self.pixels, &mut self.mixer)?
            {
                self.generation += 1;
            }
        }
        if self
            .player
            .advance(frames, &mut self.pixels, &mut self.mixer)?
        {
            self.generation += 1;
        }
        Ok(())
    }
}
