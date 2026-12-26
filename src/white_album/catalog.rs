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
        let mut special = false;
        let mut overrides = Vec::new();
        let mut reward = 0;
        let (day, span, days, period, places) = if panel {
            let _rank = self.number()?;
            reward = self.number()? as i32;
            special = self.number()? != 0;
            overrides = self.list(|s| Ok((s.number()?, s.number()?)))?;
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
        let required = self.names()?;
        let any = self.names()?;
        let excluded = self.names()?;
        let not_all = self.names()?;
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
            special,
            reward,
            overrides,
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

pub(super) enum Target {
    Register(usize),
    Completed(String),
}
pub(super) struct Expression {
    pub target: Target,
    pub op: u32,
    pub source: u32,
    pub values: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Event {
    pub special: bool,
    pub reward: i32,
    pub overrides: Vec<(u32, u32)>,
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
impl Event {
    // Ending flags come from the event's assignment, not an event-name list.
    // New game keeps the seven primary clear flags and the alternate flag 173.
    pub fn clear_register(&self) -> Option<usize> {
        if self.transition != 4 {
            return None;
        }
        self.changes.iter().find_map(|e| match e.target {
            Target::Register(n @ (165..=168 | 170..=173))
                if e.op == 2 && e.values.first() == Some(&1) =>
            {
                Some(n)
            }
            _ => None,
        })
    }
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
    pub fn register(&self, id: usize) -> i32 {
        self.registers.get(&id).copied().unwrap_or(0)
    }
    pub fn set_day(&mut self, day: u32, period: u32) {
        // The weekly conversation budget starts on November 6.
        if day.saturating_sub(5) / 7 > self.day.saturating_sub(5) / 7 {
            for index in 190..=198 {
                self.registers.remove(&index);
            }
        }
        for id in 97..=105 {
            if let Some(n) = self.registers.get_mut(&id) {
                *n = (*n + self.day as i32 - day as i32).max(0);
            }
        }
        self.day = day;
        self.period = period;
    }
    pub fn begin_conversation(&mut self, actor: usize) {
        let mask = self.register(156 + actor) as u32 >> 16;
        self.registers.insert(156 + actor, mask as i32);
        *self.registers.entry(190 + actor).or_default() += 1;
    }

    pub fn award_topic(&mut self, panel: &Event) {
        let index = 111 + panel.group as usize * 5 + panel.kind as usize;
        let points = self.registers.entry(index).or_default();
        *points = points.saturating_add(panel.reward).max(0);
    }
    pub fn condition(&self, expr: &Expression) -> bool {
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
                if actor == 14 {
                    return true;
                }
                let mut appointments = self.schedule.values().filter(|entry| entry.3 == actor);
                if offset == 0 {
                    // A zero displacement requires a current appointment.
                    // Future-day checks instead require a free date.
                    appointments.any(|&(start, len, slot, _)| {
                        slot == self.period
                            && start >= self.day
                            && start < self.day.saturating_add(len)
                    })
                } else {
                    !appointments.any(|entry| entry.0 == self.day.wrapping_add(offset))
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_day_appointment_is_required_but_future_conflict_is_excluded() {
        let mut state = State::default();
        let mut event = Event {
            enabled: true,
            key: "visit".into(),
            period: 3,
            conflicts: vec![(15, 0)],
            ..Event::default()
        };
        assert!(!state.eligible(&event, true));
        state.schedule("visit", 0, 0, 1, 15);
        assert!(state.eligible(&event, true));
        event.conflicts = vec![(15, 1)];
        assert!(state.eligible(&event, true));
        state.schedule("tomorrow", 1, 0, 1, 15);
        assert!(!state.eligible(&event, true));
    }

    #[test]
    fn effect_and_choice_state_survive_calendar_jump() {
        let mut state = State::default();
        let event = Event {
            key: "first".into(),
            changes: vec![Expression {
                target: Target::Register(3),
                op: 2,
                source: 2,
                values: vec![4],
            }],
            transition: 2,
            jump_day: 3,
            jump_period: 1,
            after: 3,
            ..Event::default()
        };
        state.finish(&event);
        let target = Event {
            enabled: true,
            key: "second".into(),
            day: 3,
            days: 4,
            span: 1,
            period: 1,
            required: vec!["first".into()],
            conditions: vec![Expression {
                target: Target::Register(3),
                op: 4,
                source: 2,
                values: vec![4],
            }],
            ..Event::default()
        };
        assert!(state.eligible(&target, false));
        state.set_day(4, 1);
        assert!(!state.eligible(&target, false));
    }
}
