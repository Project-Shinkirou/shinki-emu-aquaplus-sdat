use crate::{invalid, take, word, Result};
use std::collections::HashMap;

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn number(&mut self) -> Result<u32> {
        word(&mut self.0)
    }
    fn name(&mut self) -> Result<String> {
        let len = self.number()? as usize;
        if len == 0 {
            return Ok(String::new());
        }
        if !len.is_multiple_of(4) {
            return Err(invalid());
        }
        let bytes = take(&mut self.0, len)?;
        let end = bytes.iter().position(|&b| b == 0).ok_or_else(invalid)?;
        Ok(std::str::from_utf8(&bytes[..end])
            .map_err(|_| invalid())?
            .to_owned())
    }
    fn list<T>(&mut self, mut read: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let count = self.number()? as usize;
        if count > self.0.len() / 4 {
            return Err(invalid());
        }
        (0..count).map(|_| read(self)).collect()
    }
    fn names(&mut self) -> Result<Vec<String>> {
        self.list(Self::name)
    }
    fn expression(&mut self) -> Result<Expression> {
        let target = match self.number()? {
            0 => Target::Register(self.number()? as usize),
            1 => Target::Completed(self.name()?),
            _ => return Err(invalid()),
        };
        Ok(Expression {
            target,
            op: self.number()?,
            source: self.number()?,
            values: self.list(Self::number)?,
        })
    }
    fn record(&mut self, panel: bool, expected: u32) -> Result<Event> {
        let enabled = self.number()? != 0;
        let id = self.number()?;
        if id != expected {
            return Err(invalid());
        }
        let key = self.name()?;
        let group = self.number()?;
        let kind = self.number()?;
        let (day, span, days, period, places) = if panel {
            let _rank = self.number()?;
            let _weight = self.number()?;
            let _condition = self.number()?;
            let _pairs = self.list(|s| Ok((s.number()?, s.number()?)))?;
            (
                self.number()?,
                self.number()?,
                self.number()?,
                3,
                Vec::new(),
            )
        } else {
            (
                self.number()?,
                self.number()?,
                self.number()?,
                self.number()?,
                self.list(Self::number)?,
            )
        };
        let required = if panel { Vec::new() } else { self.names()? };
        let any = self.names()?;
        let excluded = self.names()?;
        let not_all = self.names()?;
        if panel {
            let _extra = self.names()?;
        }
        let actors = self.list(Self::number)?;
        let conditions = self.list(Self::expression)?;
        let conflicts = if panel {
            Vec::new()
        } else {
            self.list(|s| Ok((s.number()?, s.number()?)))?
        };
        let previous = self.names()?;
        let changes = self.list(Self::expression)?;
        let appointments = self.list(|s| {
            Ok((
                s.name()?,
                s.number()?,
                s.number()?,
                s.number()?,
                s.number()?,
            ))
        })?;
        let choices = self.list(Self::names)?;
        let next = self.names()?;
        let schedules = self.list(|s| Ok((s.name()?, s.number()?, s.number()?, s.number()?)))?;
        let (delta, after, transition, jump_day, jump_period, repeat, reset) = if panel {
            let transition = self.number()?;
            let jump_day = self.number()?;
            let jump_period = self.number()?;
            (0, 3, transition, jump_day, jump_period, false, Vec::new())
        } else {
            let fields = (
                self.number()?,
                self.number()?,
                self.number()?,
                self.number()?,
                self.number()?,
                self.number()? != 0,
                self.names()?,
            );
            let _related = self.names()?;
            fields
        };
        let _priority = self.number()?;
        let _last = self.number()?;
        if !panel {
            let _movie = self.name()?;
        }
        Ok(Event {
            enabled,
            key,
            group,
            kind,
            day,
            span,
            days,
            period,
            places,
            actors,
            required,
            any,
            excluded,
            not_all,
            conditions,
            conflicts,
            previous,
            changes,
            appointments,
            choices,
            next,
            schedules,
            delta,
            after,
            transition,
            jump_day,
            jump_period,
            repeat,
            reset,
        })
    }
}

enum Target {
    Register(usize),
    Completed(String),
}
struct Expression {
    target: Target,
    op: u32,
    source: u32,
    values: Vec<u32>,
}

pub(super) struct Event {
    pub enabled: bool,
    pub key: String,
    pub group: u32,
    pub kind: u32,
    day: u32,
    span: u32,
    days: u32,
    period: u32,
    pub places: Vec<u32>,
    pub actors: Vec<u32>,
    required: Vec<String>,
    any: Vec<String>,
    excluded: Vec<String>,
    not_all: Vec<String>,
    conditions: Vec<Expression>,
    conflicts: Vec<(u32, u32)>,
    previous: Vec<String>,
    changes: Vec<Expression>,
    appointments: Vec<(String, u32, u32, u32, u32)>,
    pub choices: Vec<Vec<String>>,
    pub next: Vec<String>,
    schedules: Vec<(String, u32, u32, u32)>,
    delta: u32,
    after: u32,
    pub transition: u32,
    jump_day: u32,
    jump_period: u32,
    repeat: bool,
    reset: Vec<String>,
}

pub(super) fn parse(data: &[u8], panel: bool) -> Result<Vec<Event>> {
    let (body, mut trailer) = data
        .split_at_checked(data.len().checked_sub(4).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let count = word(&mut trailer)?;
    if count == 0 || count as usize > body.len() / 4 {
        return Err(invalid());
    }
    let mut reader = Reader(body);
    let events = (0..count)
        .map(|i| reader.record(panel, i | if panel { 1 << 31 } else { 0 }))
        .collect::<Result<Vec<_>>>()?;
    if !reader.0.is_empty() {
        return Err(invalid());
    }
    Ok(events)
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct State {
    pub day: u32,
    pub period: u32,
    pub completed: HashMap<String, u32>,
    pub registers: HashMap<usize, i32>,
    pub previous: String,
    pub schedule: HashMap<String, (u32, u32, u32, u32)>,
}
impl State {
    fn register(&self, id: usize) -> i32 {
        self.registers.get(&id).copied().unwrap_or(0)
    }
    pub fn set_day(&mut self, day: u32, period: u32) {
        for id in 97..=105 {
            if let Some(n) = self.registers.get_mut(&id) {
                *n = (*n + self.day as i32 - day as i32).max(0);
            }
        }
        self.day = day;
        self.period = period;
    }
    fn condition(&self, expr: &Expression) -> bool {
        let relative = matches!(expr.target, Target::Completed(_));
        let mut lhs = match &expr.target {
            Target::Register(n) => self.register(*n),
            Target::Completed(name) => match self.completed.get(name) {
                Some(day) => *day as i32,
                None => return false,
            },
        };
        expr.values.iter().all(|&value| {
            let mut rhs = if expr.source == 0 {
                self.register(value as usize)
            } else {
                value as i32
            };
            let (left, op) = if relative {
                lhs = lhs.wrapping_add(rhs);
                rhs = lhs;
                (self.day as i32, expr.op + 3)
            } else {
                (lhs, expr.op)
            };
            match op {
                3 => left == rhs,
                4 => left >= rhs,
                5 => left <= rhs,
                6 => left > rhs,
                7 => left < rhs,
                _ => false,
            }
        })
    }
    pub fn eligible(&self, event: &Event, direct: bool) -> bool {
        let (day, span, period, _) = self.schedule.get(&event.key).copied().unwrap_or((
            event.day,
            event.span,
            event.period,
            event.group,
        ));
        let week = if self.schedule.contains_key(&event.key) {
            127
        } else {
            event.days
        };
        let seen = |s: &String| self.completed.contains_key(s);
        event.enabled
            && (direct || (!seen(&event.key) && span != 0 && !matches!(event.kind, 4 | 6)))
            && (span == 0
                || (self.day >= day
                    && self.day - day < span
                    && week & (1 << ((self.day % 7 + 6) % 7)) != 0))
            && (period == 3 || period == self.period)
            && event.required.iter().all(seen)
            && (event.any.is_empty() || event.any.iter().any(seen))
            && !event.excluded.iter().any(seen)
            && (event.not_all.is_empty() || !event.not_all.iter().all(seen))
            && event.conditions.iter().all(|e| self.condition(e))
            && event.conflicts.iter().all(|&(actor, offset)| {
                actor == 14
                    || !self.schedule.values().any(|&(start, len, slot, who)| {
                        who == actor
                            && if offset == 0 {
                                slot == self.period
                                    && start >= self.day
                                    && start < self.day.saturating_add(len)
                            } else {
                                start == self.day.wrapping_add(offset)
                            }
                    })
            })
            && (direct || event.previous.is_empty() || event.previous.contains(&self.previous))
    }
    fn schedule(&mut self, name: &str, offset: u32, period: u32, len: u32, actor: u32) {
        let mut day = self.day.wrapping_add(offset);
        if offset >> 30 == 2 {
            day = self.day;
            let mask = offset & 255;
            if !mask.is_power_of_two() || mask > 64 || day >= 120 {
                return;
            }
            for _ in 0..((offset >> 8) & 255) {
                day += 1;
                while !(day + 6).is_multiple_of(7) {
                    day += 1;
                }
            }
            while (day + 6) % 7 != mask.trailing_zeros() {
                day += 1;
            }
        }
        self.schedule
            .insert(name.to_owned(), (day, len, period, actor));
    }
    pub fn finish(&mut self, event: &Event) {
        for effect in &event.changes {
            if let (Target::Register(id), Some(&v)) = (&effect.target, effect.values.first()) {
                let n = self.registers.entry(*id).or_default();
                *n = match effect.op {
                    0 => n.wrapping_add(v as i32),
                    1 => n.wrapping_sub(v as i32),
                    2 => v as i32,
                    _ => *n,
                };
            }
        }
        for (key, offset, period, len, actor) in &event.appointments {
            self.schedule(key, *offset, *period, *len, *actor);
        }
        for (key, offset, period, len) in &event.schedules {
            self.schedule(key, *offset, *period, *len, 14);
        }
        if !event.repeat {
            self.completed.insert(event.key.clone(), self.day);
        }
        for key in &event.reset {
            self.completed.remove(key);
        }
        self.previous.clone_from(&event.key);
        self.set_day(
            self.day.wrapping_add(event.delta),
            if event.after == 3 {
                self.period
            } else {
                event.after
            },
        );
        if event.transition == 2 {
            self.set_day(event.jump_day, event.jump_period);
        }
    }
}
