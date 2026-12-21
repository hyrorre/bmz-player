//! beatoraja key-log factories. A captured getter reads the current play
//! snapshot, even when the skin constructed it during loading or before retry.

use super::*;
use bmz_skin_document::{
    KEY_LOG_SLOTS, KeyLogSlot, KeyPressTotals, SkinKeyLogFrame, SkinKeyLogLane,
};

pub(super) struct Binding<'a, S: Send + 'static> {
    lua: &'a Lua,
    previous: Option<S>,
}

// Live history and profile totals have separate lifetimes (notably in READY).
// mlua keys app data by type, so nested callback scopes restore each independently.
pub(super) fn bind<'a, S: Send + Clone + 'static>(
    lua: &'a Lua,
    frame: Option<&S>,
) -> Binding<'a, S> {
    let previous = match frame {
        Some(frame) => lua.set_app_data(frame.clone()),
        None => lua.remove_app_data(),
    };
    Binding { lua, previous }
}

impl<S: Send + 'static> Drop for Binding<'_, S> {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.lua.set_app_data(previous);
        } else {
            self.lua.remove_app_data::<S>();
        }
    }
}

fn getter<T: mlua::IntoLua>(
    lua: &Lua,
    probe: &Arc<Mutex<MainStateProbe>>,
    mut read: impl FnMut(Option<&SkinKeyLogFrame>) -> T + Send + 'static,
) -> mlua::Result<Function> {
    snapshot_getter(lua, probe, move |_, frame| read(frame))
}

// A getter may read additional VM-local state. Never let the inference
// VM fold a missing snapshot into a constant when the skin is loaded.
pub(super) fn snapshot_getter<S: Send + 'static, T: mlua::IntoLua>(
    lua: &Lua,
    probe: &Arc<Mutex<MainStateProbe>>,
    mut read: impl FnMut(&Lua, Option<&S>) -> T + Send + 'static,
) -> mlua::Result<Function> {
    let probe = probe.clone();
    lua.create_function_mut(move |lua, ()| {
        let frame = lua.app_data_ref::<S>();
        if frame.is_none()
            && probe.lock().map_err(|_| mlua::Error::runtime("probe lock poisoned"))?.inferring
        {
            return Err(mlua::Error::runtime("key log requires runtime evaluation"));
        }
        Ok(read(lua, frame.as_deref()))
    })
}

#[derive(Clone, Copy)]
struct LaneRef(i32, i32);

impl LaneRef {
    fn get(self, frame: Option<&SkinKeyLogFrame>) -> Option<&SkinKeyLogLane> {
        frame?.log.lane(self.0, self.1)
    }

    fn slot(self, frame: Option<&SkinKeyLogFrame>, slot: i32) -> Option<&KeyLogSlot> {
        self.get(frame)?.slots.get(slot.checked_sub(1)? as usize)?.as_ref()
    }
}

// Sum each kind as many times as requested, without retaining a Lua table or
// allocating a vector proportional to an untrusted length.
struct Kinds([u8; 10]);

impl Kinds {
    fn parse(value: Value) -> mlua::Result<Self> {
        const NAMES: [&str; 10] =
            ["press", "empty", "pg", "gr", "gd", "bd", "pr", "ms", "fast", "slow"];
        let mut counts = [0; 10];
        let mut add = |name: mlua::String| -> mlua::Result<()> {
            let i = NAMES
                .iter()
                .position(|kind| name.as_bytes().as_ref() == kind.as_bytes())
                .ok_or_else(|| mlua::Error::runtime("key_log: unknown kind"))?;
            counts[i] += 1;
            Ok(())
        };
        match value {
            Value::String(name) => add(name)?,
            Value::Table(t) if (1..=64).contains(&t.raw_len()) => {
                for i in 1..=t.raw_len() {
                    add(t.raw_get(i)?)?;
                }
            }
            _ => return Err(mlua::Error::runtime("key_log: expected a kind or 1..64 kinds")),
        }
        Ok(Self(counts))
    }

    fn sum(&self, lane: &SkinKeyLogLane) -> u64 {
        self.0
            .iter()
            .zip(lane.counts)
            .fold(0u64, |sum, (&n, count)| sum.saturating_add(count.saturating_mul(u64::from(n))))
    }
}

pub(super) fn install(
    lua: &Lua,
    table: &Table,
    probe: &Arc<Mutex<MainStateProbe>>,
) -> mlua::Result<()> {
    table.set("key_log_slots", KEY_LOG_SLOTS)?;
    let p = probe.clone();
    table.set(
        "key_log_total",
        lua.create_function(move |lua, (side, offset, scope): (i32, i32, Option<String>)| {
            let today = match scope.as_deref() {
                None | Some("total") => false,
                Some("today") => true,
                _ => return Err(mlua::Error::runtime("key_log_total: expected total or today")),
            };
            snapshot_getter(lua, &p, move |_, totals: Option<&Arc<KeyPressTotals>>| {
                let Some(totals) = totals else { return 0 };
                let counts = if today { &totals.today } else { &totals.total };
                counts
                    .get(side as usize)
                    .and_then(|lanes| lanes.get(offset as usize))
                    .map_or(0, |&n| n.min(i32::MAX as u64) as i32)
            })
        })?,
    )?;
    for (field, release) in [("key_log_timer", false), ("key_log_release_timer", true)] {
        let probe = probe.clone();
        table.set(
            field,
            lua.create_function(move |lua, (side, offset, slot): (i32, i32, i32)| {
                getter(lua, &probe, move |frame| {
                    let time = LaneRef(side, offset).slot(frame, slot).and_then(|press| {
                        if release { press.release_us } else { Some(press.time_us) }
                    });
                    time.unwrap_or(i64::from(TIMER_OFF_VALUE))
                })
            })?,
        )?;
    }
    let p = probe.clone();
    table.set(
        "key_log_judge",
        lua.create_function(move |lua, (side, offset, slot): (i32, i32, i32)| {
            getter(lua, &p, move |frame| {
                LaneRef(side, offset).slot(frame, slot).map_or(0, |press| press.judge)
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_count",
        lua.create_function(move |lua, (side, offset, kinds): (i32, i32, Value)| {
            let kinds = Kinds::parse(kinds)?;
            getter(lua, &p, move |frame| {
                LaneRef(side, offset)
                    .get(frame)
                    .map_or(0, |lane| kinds.sum(lane).min(i32::MAX as u64) as i32)
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_rate",
        lua.create_function(move |lua, opts: Table| {
            let reference =
                LaneRef(opts.get::<Option<i32>>("side")?.unwrap_or_default(), opts.get("offset")?);
            let kinds = Kinds::parse(opts.get("kinds")?)?;
            let of = match opts.get("of")? {
                Value::Nil => Kinds([1, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                other => Kinds::parse(other)?,
            };
            let max_lane = match opts.get::<Option<String>>("scale")?.as_deref() {
                None | Some("lane") => false,
                Some("max_lane") => true,
                _ => return Err(mlua::Error::runtime("key_log_rate: invalid scale")),
            };
            getter(lua, &p, move |frame| {
                let Some(frame) = frame else { return 0.0 };
                let Some(lane) = reference.get(Some(frame)) else { return 0.0 };
                let denominator = if max_lane {
                    frame
                        .log
                        .lanes()
                        .iter()
                        .filter(|other| other.side == lane.side)
                        .map(|other| of.sum(other))
                        .max()
                        .unwrap_or(0)
                } else {
                    of.sum(lane)
                };
                if denominator == 0 {
                    0.0
                } else {
                    (kinds.sum(lane) as f32 / denominator as f32).min(1.0)
                }
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_interval",
        lua.create_function(move |lua, (side, offset): (i32, i32)| {
            getter(lua, &p, move |frame| {
                LaneRef(side, offset)
                    .get(frame)
                    .and_then(SkinKeyLogLane::latest)
                    .and_then(|press| press.interval_us)
                    .map_or(i32::MIN, |us| {
                        (us / 1000).clamp(i32::MIN as i64, i32::MAX as i64) as i32
                    })
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_chatter_timer",
        lua.create_function(move |lua, (side, offset, ms): (i32, i32, i64)| {
            let threshold = ms.saturating_mul(1000);
            getter(lua, &p, move |frame| {
                let time = LaneRef(side, offset).get(frame).and_then(|lane| {
                    lane.slots
                        .iter()
                        .flatten()
                        .filter(|press| press.interval_us.is_some_and(|us| us < threshold))
                        .map(|press| press.time_us)
                        .max()
                });
                time.unwrap_or(i64::from(TIMER_OFF_VALUE))
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_hits",
        lua.create_function(move |lua, (window, update): (i64, Option<i64>)| {
            let window = window.saturating_mul(1000);
            let update = update.unwrap_or_default().saturating_mul(1000);
            let mut cache: Option<(Arc<()>, i64, usize)> = None;
            getter(lua, &p, move |frame| {
                let Some(frame) = frame else {
                    cache = None;
                    return 0;
                };
                let session = frame.log.session();
                if let Some((last_session, last, hits)) = &cache
                    && Arc::ptr_eq(last_session, session)
                    && frame.now_us >= *last
                    && frame.now_us.saturating_sub(*last) < update
                {
                    return *hits;
                }
                let start = frame.now_us.saturating_sub(window);
                let hits = frame
                    .log
                    .history()
                    .iter()
                    .rev()
                    .take_while(|press| press.time_us > start)
                    .count();
                if update > 0 {
                    cache = Some((session.clone(), frame.now_us, hits));
                }
                hits
            })
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_log_total_defers_inference_and_restores_nested_profile_bindings() -> mlua::Result<()> {
        let lua = Lua::new();
        let table = lua.create_table()?;
        let probe = Arc::new(Mutex::new(MainStateProbe::default()));
        install(&lua, &table, &probe)?;
        let factory: Function = table.get("key_log_total")?;
        let total: Function = factory.call((0, 1))?;
        let today: Function = factory.call((0, 1, "today"))?;
        probe.lock().unwrap().inferring = true;
        assert!(total.call::<i32>(()).is_err());
        probe.lock().unwrap().inferring = false;
        let read = || -> mlua::Result<(i32, i32)> { Ok((total.call(())?, today.call(())?)) };
        assert_eq!(read()?, (0, 0));
        let mut saved = KeyPressTotals::default();
        saved.total[0][1] = 14;
        saved.today[0][1] = 3;
        {
            let _profile = bind(&lua, Some(&Arc::new(saved)));
            assert_eq!(read()?, (14, 3));
            {
                let _other = bind(&lua, None::<&Arc<KeyPressTotals>>);
                assert_eq!(read()?, (0, 0));
            }
            assert_eq!(read()?, (14, 3));
        }
        assert_eq!(read()?, (0, 0));
        Ok(())
    }
}
