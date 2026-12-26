use crate::{invalid, Instruction, Result, Token};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Cursor {
    pub name: String,
    pub offset: usize,
    pub delay: u32,
    pub time: i32,
    pub light: i32,
    repeat: Option<(usize, i32)>,
}

impl Cursor {
    pub fn new(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
    pub fn tick(&mut self, frames: u32) {
        self.delay = self.delay.saturating_sub(frames);
    }
    pub fn fetch<'a>(&mut self, code: &'a [u8]) -> Result<Option<Instruction<'a>>> {
        let mut src = code.get(self.offset..).ok_or_else(invalid)?;
        if src.is_empty() {
            return Ok(None);
        }
        let op = Instruction::read(&mut src)?;
        self.offset = code.len() - src.len();
        Ok(Some(op))
    }
    pub fn control(&mut self, op: u8, args: &[i32]) -> Result<bool> {
        match op {
            // The loader converts Start and Run to the internal separator.
            17 | 20 => (),
            19 => {
                self.delay = (*args.first().ok_or_else(invalid)?)
                    .try_into()
                    .map_err(|_| invalid())?
            }
            48 => {
                self.time = args.first().copied().unwrap_or(0);
                self.light = args.get(1).copied().unwrap_or(0);
            }
            63 => self.repeat = Some((self.offset, *args.first().ok_or_else(invalid)?)),
            64 => {
                let (target, left) = self.repeat.ok_or_else(invalid)?;
                if left == 0 {
                    self.repeat = None;
                } else {
                    self.offset = target;
                    self.repeat = Some((target, if left < 0 { left } else { left - 1 }));
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
impl Token<'_> {
    pub(crate) fn text(&self) -> Result<&str> {
        let Self::Text { bytes, .. } = self else {
            return Err(invalid());
        };
        std::str::from_utf8(bytes).map_err(|_| invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_argument_does_not_advance_the_cursor() {
        let mut cursor = Cursor::default();
        assert!(cursor.fetch(&[19, 1, 0, 42, 0, 0]).is_err());
        assert_eq!(cursor.offset, 0);
        let wait = cursor.fetch(&[19, 1, 0, 42, 0, 0, 0]).unwrap().unwrap();
        assert_eq!(wait.args, [Token::Integer(42)]);
    }

    #[test]
    fn loops_resume_at_the_first_body_instruction_after_restore() {
        let mut cursor = Cursor {
            offset: 7,
            ..Cursor::default()
        };
        cursor.control(63, &[1]).unwrap();
        cursor.offset = 16;
        cursor.control(64, &[]).unwrap();
        let mut restored: Cursor =
            serde_json::from_slice(&serde_json::to_vec(&cursor).unwrap()).unwrap();
        assert_eq!(restored.offset, 7);
        restored.offset = 16;
        restored.control(64, &[]).unwrap();
        assert_eq!(restored.offset, 16);
        assert!(restored.control(64, &[]).is_err());
    }
}
