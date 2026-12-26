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
}
impl Game {
    pub fn game_id(root: &Path) -> Result<String> {
        Ok(Edition::load(root)?.identity())
    }
    pub fn open(root: &Path, data: Option<&Path>) -> Result<Self> {
        let edition = Edition::load(root)?;
        let mut mixer = Mixer::open(root)?;
        let mut pixels = vec![0; W * H * 4];
        let mut player = Player::open(root, edition, data)?;
        player.start(&mut pixels, &mut mixer)?;
        Ok(Self {
            player,
            mixer,
            pixels,
            generation: 1,
            fraction: 0,
        })
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn audio(&mut self, stereo: &mut [f32]) {
        self.player.audio(&mut self.mixer, stereo)
    }
    pub fn finished(&self) -> bool {
        self.player.finished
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
                abi::INPUT_POINTER_BUTTON
                    if e.pressed == 1 && e.button == abi::BUTTON_SECONDARY =>
                {
                    Action::Back
                }
                abi::INPUT_POINTER_BUTTON if e.pressed == 1 && e.button == abi::BUTTON_PRIMARY => {
                    Action::Pointer(e.x as i32, e.y as i32, true)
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
