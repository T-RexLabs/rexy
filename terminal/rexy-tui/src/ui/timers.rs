//! `rexy.defer` and `rexy.every`: callbacks that run after a delay.
//!
//! The client checks timers on its refresh tick, so a timer can run up to
//! one tick after it is due.

use rexy_lua::mlua::{self, Function, Lua, Table};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_TIMERS: usize = 16;
const MIN_INTERVAL: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(24 * 60 * 60);

struct Timer {
    due: Instant,
    every: Option<Duration>,
    callback: Function,
}

#[derive(Default)]
pub(crate) struct Timers {
    next_id: u32,
    entries: BTreeMap<u32, Timer>,
}

pub(crate) type SharedTimers = Rc<RefCell<Timers>>;

impl Timers {
    /// Returns the callbacks that are due and schedules their next run.
    pub(crate) fn take_due(&mut self, now: Instant) -> Vec<(u32, Function)> {
        let due: Vec<u32> = self
            .entries
            .iter()
            .filter(|(_, timer)| timer.due <= now)
            .map(|(id, _)| *id)
            .collect();
        let mut callbacks = Vec::with_capacity(due.len());
        for id in due {
            let Some(timer) = self.entries.get_mut(&id) else {
                continue;
            };
            callbacks.push((id, timer.callback.clone()));
            match timer.every {
                Some(every) => timer.due = now + every,
                None => {
                    self.entries.remove(&id);
                }
            }
        }
        callbacks
    }

    pub(crate) fn cancel(&mut self, id: u32) {
        self.entries.remove(&id);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    fn schedule(&mut self, delay: Duration, every: bool, callback: Function) -> mlua::Result<u32> {
        if self.entries.len() >= MAX_TIMERS {
            return Err(mlua::Error::runtime("At most 16 timers can be active"));
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.entries.insert(
            id,
            Timer {
                due: Instant::now() + delay,
                every: every.then_some(delay),
                callback,
            },
        );
        Ok(id)
    }
}

/// Adds `defer`, `every`, and `cancel` to the `rexy` table.
pub(crate) fn install(lua: &Lua, rexy: &Table, timers: &SharedTimers) -> mlua::Result<()> {
    for (name, every) in [("defer", false), ("every", true)] {
        let timers = Rc::clone(timers);
        rexy.set(
            name,
            lua.create_function(move |_, (milliseconds, callback): (u64, Function)| {
                let delay = Duration::from_millis(milliseconds);
                let shortest = if every { MIN_INTERVAL } else { Duration::ZERO };
                if delay < shortest || delay > MAX_DELAY {
                    return Err(mlua::Error::runtime(
                        "Use a delay up to 24 hours; rexy.every needs at least 100 ms",
                    ));
                }
                timers.borrow_mut().schedule(delay, every, callback)
            })?,
        )?;
    }
    let canceller = Rc::clone(timers);
    rexy.set(
        "cancel",
        lua.create_function(move |_, id: u32| {
            canceller.borrow_mut().cancel(id);
            Ok(())
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_lua::Engine;
    use std::path::Path;

    #[test]
    fn runs_one_shot_and_repeating_timers_until_cancelled() -> mlua::Result<()> {
        let timers = SharedTimers::default();
        let engine = Engine::new()?;
        let rexy = engine.lua().create_table()?;
        install(engine.lua(), &rexy, &timers)?;
        engine.lua().globals().set("rexy", rexy)?;
        let ids: Vec<u32> = engine.evaluate(
            b"return { rexy.defer(0, function() end), rexy.every(100, function() end) }",
            Path::new("ui.lua"),
        )?;

        let later = Instant::now() + Duration::from_millis(150);
        let due: Vec<u32> = timers
            .borrow_mut()
            .take_due(later)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(due, ids);
        let again: Vec<u32> = timers
            .borrow_mut()
            .take_due(later + Duration::from_millis(100))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(again, [ids[1]]);

        engine.evaluate_value(
            format!("rexy.cancel({})", ids[1]).as_bytes(),
            Path::new("ui.lua"),
        )?;
        assert!(timers.borrow_mut().take_due(later + MAX_DELAY).is_empty());
        for source in [
            "rexy.every(10, function() end)",
            "rexy.defer(90000000, function() end)",
            "for _ = 1, 17 do rexy.defer(1000, function() end) end",
        ] {
            assert!(
                engine
                    .evaluate_value(source.as_bytes(), Path::new("ui.lua"))
                    .is_err(),
                "{source}"
            );
        }
        Ok(())
    }
}
