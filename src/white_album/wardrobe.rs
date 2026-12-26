use crate::{invalid, portrait::Pose, Pack, Result};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Context {
    day: u32,
    place: Option<u32>,
    costume: Option<u32>,
}

impl Context {
    pub fn new(day: u32, place: Option<u32>, overrides: &[(u32, u32)]) -> Self {
        let costume = overrides
            .iter()
            .find(|&&(key, _)| Some(key) == place)
            .map(|&(_, value)| value);
        Self {
            day,
            place,
            costume,
        }
    }

    // C packs the model, costume and expression into decimal digits. Only
    // panel events substitute the hundreds digit; 1xxxxx locks it explicitly.
    pub fn resolve(&self, mask: i32, code: i32) -> Result<i32> {
        let speaker = speaker(mask)?;
        let code = u32::try_from(code).map_err(|_| invalid())?;
        let base = code % 100_000;
        let Some(place) = self.place else {
            return Ok(base as i32);
        };
        let dress = |n: u32| (base - base / 100 % 10 * 100 + n * 100) as i32;
        if code >= 200_000 {
            if let Some(costume) = self.costume {
                return Ok(dress(costume));
            }
        } else if code >= 100_000 {
            return Ok(base as i32);
        }
        let winter = (79..=119).contains(&self.day); // Jan 19 through Feb 28
        Ok(match (speaker, place) {
            (0, 8) if (45..=53).contains(&self.day) => dress(3),
            (0 | 1, 8) => dress(if winter { 3 } else { 1 }),
            (4, 3) | (6, 8) => dress(1),
            (4, 0..=10) => match (self.day + 6) % 7 {
                0 => dress(3),
                1..=5 => dress(0),
                _ => base as i32,
            },
            (0 | 6 | 7, 0..=10) | (1, 6) => dress(0),
            _ => base as i32,
        })
    }
}

fn speaker(mask: i32) -> Result<u32> {
    match mask.trailing_zeros() {
        0 => Ok(13),
        bit @ 1..=13 => Ok(bit - 1),
        _ => Err(invalid()),
    }
}

pub(super) fn pose(args: &[i32]) -> Result<Pose> {
    let &[mask, code, position, _, ..] = args else {
        return Err(invalid());
    };
    let center = match position {
        0 => 570.0,
        1 => 960.0,
        2 => 1350.0,
        3 => 780.0,
        _ => return Err(invalid()),
    };
    Ok(Pose {
        mask,
        name: format!("C{:x}{:03}", speaker(mask)?, code % 100_000 / 100),
        center,
        expression: code % 100 * 10,
    })
}

type Ramp = [u8; 768];
pub(super) struct Palettes {
    ramps: HashMap<String, Ramp>,
    tint: Ramp,
}

impl Palettes {
    pub fn open(root: &Path, tint: Ramp) -> Result<Self> {
        let bytes = std::fs::read(root.join("Data/Game/AMP.pck"))?;
        let mut ramps = HashMap::new();
        for file in Pack::parse(&bytes)?.entries() {
            let (name, data) = file?;
            let name = std::str::from_utf8(name).map_err(|_| invalid())?;
            ramps.insert(
                name.to_ascii_lowercase(),
                data.try_into().map_err(|_| invalid())?,
            );
        }
        Ok(Self { ramps, tint })
    }

    pub fn select(&self, background: &str, time: i32, mode: i32) -> Lighting {
        let custom = background
            .strip_suffix(".tex")
            .map(|name| format!("{name}.bin"));
        let palette = custom
            .filter(|name| self.ramps.contains_key(name))
            .or_else(|| {
                Some(match time {
                    1 => "evening.bin".into(),
                    2 => "night.bin".into(),
                    3 => "nt_room.bin".into(),
                    4 => "nt_room2.bin".into(),
                    5 => "morning.bin".into(),
                    20..=25 => format!("light{}.bin", time - 19),
                    _ => return None,
                })
            });
        Lighting { palette, mode }
    }

    pub fn apply(&self, pixels: &mut [u8], light: &Lighting) {
        let ramp = light.palette.as_ref().and_then(|key| self.ramps.get(key));
        if ramp.is_none() && light.mode == 0 {
            return;
        }
        for p in pixels.as_chunks_mut::<4>().0 {
            if let Some(ramp) = ramp {
                for i in 0..3 {
                    p[i] = ramp[i * 256 + p[i] as usize];
                }
            }
            match light.mode {
                1 => p[..3].iter_mut().for_each(|v| *v = !*v),
                2..=4 => {
                    let y = ((76 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8;
                    match light.mode {
                        2 => p[..3].fill(y),
                        3 => {
                            let i = y as usize;
                            p[..3].copy_from_slice(&[
                                self.tint[i],
                                self.tint[256 + i],
                                self.tint[512 + i],
                            ]);
                        }
                        _ => p[..3]
                            .iter_mut()
                            .for_each(|v| *v = ((y as u16 + *v as u16) >> 1) as u8),
                    }
                }
                _ => (),
            }
        }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Lighting {
    pub palette: Option<String>,
    pub mode: i32,
}
