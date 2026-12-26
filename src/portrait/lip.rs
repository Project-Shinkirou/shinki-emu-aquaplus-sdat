use crate::{invalid, string, word, Result};
use std::collections::HashMap;

pub(super) struct LipTable(HashMap<String, HashMap<i32, (i32, usize)>>);
impl LipTable {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let size = word(&mut &bytes[..])? as usize;
        let rows = bytes.get(..size).ok_or_else(invalid)?;
        if size == 0 || !size.is_multiple_of(56) {
            return Err(invalid());
        }
        let mut table = HashMap::new();
        for record in rows.as_chunks::<56>().0 {
            let ptr = |i: usize| -> Result<&[u8]> {
                let offset = word(&mut &record[i * 4..])? as usize;
                bytes.get(offset..).ok_or_else(invalid)
            };
            let key = std::str::from_utf8(string(&mut ptr(0)?)?).map_err(|_| invalid())?;
            let mut expressions = HashMap::new();
            let (mut ids, mut sets, mut periods) = (ptr(2)?, ptr(11)?, ptr(12)?);
            for _ in 0..word(&mut &record[4..])? {
                let expression = word(&mut ids)? as i32;
                let set = word(&mut sets)? as i32;
                let period = word(&mut periods)? as usize;
                if set >= 0 && period > 0 {
                    expressions.insert(expression * 10, (set, period));
                }
            }
            table.insert(key.to_owned(), expressions);
        }
        Ok(Self(table))
    }
    pub fn sequence(
        &self,
        model: &str,
        expression: i32,
        files: &HashMap<Vec<u8>, &[u8]>,
    ) -> Result<Option<Cycle>> {
        let Some(&(set, period)) = self.0.get(model).and_then(|t| t.get(&expression)) else {
            return Ok(None);
        };
        let Some(raw) = files.get(format!("lipsync{set}.bin").as_bytes()) else {
            return Ok(None);
        };
        let mut ids: Vec<_> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&v| u32::from_be_bytes(v))
            .take_while(|&v| v != u32::MAX)
            .collect();
        if ids.len() < 2 {
            return Err(invalid());
        }
        for i in (1..ids.len() - 1).rev() {
            ids.push(ids[i]);
        }
        Ok(Some(Cycle { ids, period }))
    }
}
pub(super) struct Cycle {
    ids: Vec<u32>,
    period: usize,
}
impl Cycle {
    pub fn layer(&self, tick: usize) -> u32 {
        self.ids[tick / self.period % self.ids.len()]
    }
}
pub(super) struct Envelope {
    bytes: Vec<u8>,
    tick: usize,
    rate: usize,
    end: usize,
    mask: i32,
}
impl Envelope {
    pub fn read(bytes: Vec<u8>, mask: i32) -> Result<Self> {
        if bytes.get(8..16) != Some(b"WAVEfmt ") || bytes.get(36..40) != Some(b"data") {
            return Err(invalid());
        }
        let rate = word(&mut &bytes[24..])? as usize / 60;
        let end = word(&mut &bytes[40..])? as usize;
        if rate == 0 || end > bytes.len() - 44 {
            return Err(invalid());
        }
        Ok(Self {
            bytes,
            tick: 0,
            rate,
            end,
            mask,
        })
    }
    pub fn advance(&mut self, frames: u32) -> bool {
        self.tick = self.tick.saturating_add(frames as usize);
        self.tick.saturating_mul(self.rate) < self.end
    }
    pub fn mouth(&self, mask: i32, cycle: &Cycle) -> Option<u32> {
        let index = self.tick * self.rate;
        (self.mask & mask != 0 && index < self.end && self.bytes[44 + index] >= 4)
            .then(|| cycle.layer(self.tick))
    }
}
