//! Release-specific read-only native tables. No executable is loaded as code.
use super::catalog::{Event, Expression, State, Target};
use crate::{graphics::Atlas, invalid, Result};
use object::{read::pe::PeFile32, Object, ObjectSection};
use std::{fs, path::Path};

struct Tables<'a>(PeFile32<'a>);
impl<'a> Tables<'a> {
    fn bytes(&self, address: u32, len: usize) -> Result<&'a [u8]> {
        self.0
            .sections()
            .find_map(|section| {
                section
                    .data_range(address.into(), len as u64)
                    .ok()
                    .flatten()
            })
            .ok_or_else(invalid)
    }
    fn words(&self, address: u32, count: u32) -> Result<Vec<u32>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > 4096 {
            return Err(invalid());
        }
        Ok(self
            .bytes(address, count as usize * 4)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&v| u32::from_le_bytes(v))
            .collect())
    }
    fn string(&self, address: u32) -> Result<String> {
        let mut bytes = self.bytes(address, 32)?;
        let s = crate::string(&mut bytes)?;
        Ok(std::str::from_utf8(s).map_err(|_| invalid())?.to_owned())
    }
    fn strings(&self, values: &[u32]) -> Result<Vec<String>> {
        self.words(values[1], values[0])?
            .into_iter()
            .map(|p| self.string(p))
            .collect()
    }
    fn conditions(&self, fields: &[u32]) -> Result<Vec<Expression>> {
        let mut values = Vec::new();
        for row in self
            .words(fields[1], fields[0].checked_mul(6).ok_or_else(invalid)?)?
            .as_chunks::<6>()
            .0
        {
            let target = match row[0] {
                0 => Target::Register(row[1] as usize),
                1 => Target::Completed(self.string(row[1])?),
                _ => return Err(invalid()),
            };
            values.push(Expression {
                target,
                op: row[2],
                source: row[3],
                values: self.words(row[5], row[4])?,
            });
        }
        Ok(values)
    }
}
struct Encounter {
    actor: u32,
    place: u32,
    required: Vec<String>,
    excluded: Vec<String>,
    conditions: Vec<Expression>,
}
struct Card {
    day: u32,
    image: usize,
    required: Vec<String>,
    any: Vec<String>,
    excluded: Vec<String>,
}
pub(super) struct Calendar {
    days: Vec<Vec<Encounter>>,
    topics: Vec<Vec<(usize, usize)>>,
    cards: Vec<Card>,
    pub speakers: Vec<String>,
    pub tint: [u8; 768],
}
impl Calendar {
    pub fn open(root: &Path, panels: &[Event]) -> Result<Self> {
        for item in fs::read_dir(root)? {
            let entry = item?;
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
                || !entry.file_type()?.is_file()
                || entry.metadata()?.len() > 32 * 1024 * 1024
            {
                continue;
            }
            let bytes = fs::read(path)?;
            let Ok(file) = PeFile32::parse(bytes.as_slice()) else {
                continue;
            };
            let tables = Tables(file);
            if tables.bytes(0x5cc398, 8).ok() != Some(&[4, 0, 0, 0, 2, 0, 0, 0][..]) {
                continue;
            }
            return Self::read(&tables, panels);
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "missing compatible Steam PC encounter tables",
        ))
    }
    fn read(t: &Tables<'_>, panels: &[Event]) -> Result<Self> {
        let mut days: Vec<Vec<Encounter>> = (0..120).map(|_| Vec::new()).collect();
        for (i, row) in t
            .words(0x5cc398, 116 * 3)?
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
        {
            if row[0] as usize != i + 4 || row[1] > 9 {
                return Err(invalid());
            }
            for r in t.words(row[2], row[1] * 13)?.as_chunks::<13>().0 {
                if r[0] > 8 || r[1] > 10 || r[12] != r[0] + 11 || r[4] != 0 || r[8] != 0 {
                    return Err(invalid());
                }
                days[i + 4].push(Encounter {
                    actor: r[0],
                    place: r[1],
                    required: t.strings(&r[2..])?,
                    excluded: t.strings(&r[6..])?,
                    conditions: t.conditions(&r[10..])?,
                });
            }
        }
        let mut topics = Vec::new();
        for address in [
            0x597190, 0x5922e8, 0x596818, 0x5c9a78, 0x5c91d0, 0x5c6db8, 0x595848, 0x5cd728,
            0x593be0,
        ] {
            let mut list = Vec::new();
            for (slot, p) in t.words(address, 75)?.into_iter().enumerate() {
                if p == 0 {
                    continue;
                }
                let name = t.string(p)?;
                let index = panels
                    .iter()
                    .position(|e| e.key == name)
                    .ok_or_else(invalid)?;
                list.push((slot, index));
            }
            topics.push(list);
        }
        let mut cards = Vec::new();
        for r in t.words(0x5c77f8, 121 * 12)?.as_chunks::<12>().0 {
            if r[0] >= 120 || r[2] > 7 {
                return Err(invalid());
            }
            cards.push(Card {
                day: r[0],
                image: r[2] as usize,
                required: t.strings(&r[4..])?,
                any: t.strings(&r[6..])?,
                excluded: t.strings(&r[8..])?,
            });
        }
        let speakers = [
            0x5e0038, 0x5e0040, 0x5e0048, 0x5e0050, 0x5e00ac, 0x5e00b4, 0x5e00bc, 0x5e00c4,
            0x5e0094, 0x5e0098, 0x5e00a0, 0x5e00a8, 0x5e0108, 0x5e0110,
        ]
        .into_iter()
        .map(|addr| t.string(addr))
        .collect::<Result<_>>()?;
        Ok(Self {
            days,
            topics,
            cards,
            speakers,
            tint: t.bytes(0x5dfc68, 768)?.try_into().map_err(|_| invalid())?,
        })
    }
    pub fn panels(&self, state: &State, panels: &[Event], offset: usize) -> Vec<Destination> {
        let mut out = Vec::new();
        let Some(day) = self.days.get(state.day as usize) else {
            return out;
        };
        for candidate in day {
            let actor = candidate.actor as usize;
            if state.register(97 + actor) != 0
                || state.register(190 + actor) >= if actor == 6 { 3 } else { 2 }
                || !candidate
                    .required
                    .iter()
                    .all(|k| state.completed.contains_key(k))
                || candidate
                    .excluded
                    .iter()
                    .any(|k| state.completed.contains_key(k))
                || !candidate.conditions.iter().all(|c| state.condition(c))
            {
                continue;
            }
            let mut used = [false; 5];
            for &(slot, index) in &self.topics[actor] {
                let panel = &panels[index];
                let topic = slot / 15;
                let rank = slot % 15 / 5;
                if used[topic]
                    || state.completed.contains_key(&panel.key)
                    || !state.eligible(panel, true)
                    || (!panel.actors.is_empty() && !panel.actors.contains(&candidate.place))
                {
                    continue;
                }
                let points: i32 = (0..9).map(|i| state.register(111 + i * 5 + topic)).sum();
                if !panel.special
                    && points
                        < if topic == 4 {
                            [0, 40, 120]
                        } else {
                            [0, 50, 170]
                        }[rank]
                {
                    continue;
                }
                out.push(Destination {
                    id: offset + index,
                    place: candidate.place,
                    actor: Some(actor),
                    topic: Some(topic),
                });
                used[topic] = true;
            }
        }
        out
    }
    pub fn draw(&self, atlas: &Atlas, state: &State, pixels: &mut [u8]) -> Result<()> {
        let day = state.day;
        let card = self
            .cards
            .iter()
            .find(|c| {
                c.day == day
                    && c.required.iter().all(|k| state.completed.contains_key(k))
                    && (c.any.is_empty() || c.any.iter().any(|k| state.completed.contains_key(k)))
                    && !c.excluded.iter().any(|k| state.completed.contains_key(k))
            })
            .ok_or_else(invalid)?;
        pixels.fill(255);
        atlas.draw(pixels, card.image, 960, 540)?;
        let (month, date) = match day {
            0..=29 => (26, day + 1),
            30..=60 => (27, day - 29),
            61..=91 => (28, day - 60),
            _ => (29, day - 91),
        };
        atlas.draw(pixels, month, 666, 510)?;
        atlas.draw(pixels, 25, 814, 540)?;
        if date >= 10 {
            atlas.draw(pixels, 8 + (date / 10) as usize, 920, 540)?;
        }
        atlas.draw(pixels, 8 + (date % 10) as usize, 1048, 540)?;
        let weekday = ((day + 6) % 7) as usize;
        atlas.draw(pixels, 18 + weekday, 1270, 544)?;
        atlas.draw(pixels, 36 + weekday, 983, 680)?;
        Ok(())
    }
}
#[derive(Clone, Copy)]
pub(super) struct Destination {
    pub id: usize,
    pub place: u32,
    pub actor: Option<usize>,
    pub topic: Option<usize>,
}
