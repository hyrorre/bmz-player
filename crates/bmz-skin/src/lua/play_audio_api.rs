//! beatoraja 0.9.0 chart records and mixer functions. The same entry points
//! run in the load sandbox and the persistent VM, including captured locals.
use super::*;
use bmz_skin_document::SkinChartRecords;
use bmz_skin_document::mixer::{Bus, Effect, FREQUENCIES, MixerEdit};

pub(super) const FIRST: u8 = 50;
pub(super) const LAST: u8 = FIRST + METHODS.len() as u8 - 1;

#[derive(Clone, Copy)]
enum Method {
    Record(fn(SkinChartRecords) -> Option<u32>),
    Supported,
    EqEnabled,
    Bands,
    Frequency,
    Gain,
    SetEqEnabled,
    SetGain,
    Reset,
    Slots,
    Enabled,
    Type,
    Target,
    Param,
    SetEnabled,
    SetType,
    SetTarget,
    SetParam,
}
use Method::*;

const METHODS: &[(&str, Method)] = &[
    ("clear_best", Record(|r| Some(r.clear.into()))),
    ("minbp_best", Record(|r| r.min_bp)),
    ("maxcombo_best", Record(|r| r.max_combo)),
    ("playcount", Record(|r| Some(r.play_count))),
    ("clearcount", Record(|r| Some(r.clear_count))),
    ("equalizer_supported", Supported),
    ("equalizer_enabled", EqEnabled),
    ("equalizer_bands", Bands),
    ("equalizer_frequency", Frequency),
    ("equalizer_gain", Gain),
    ("set_equalizer_enabled", SetEqEnabled),
    ("set_equalizer_gain", SetGain),
    ("reset_equalizer", Reset),
    ("effect_supported", Supported),
    ("effect_slots", Slots),
    ("effect_enabled", Enabled),
    ("effect_type", Type),
    ("effect_target", Target),
    ("effect_param", Param),
    ("set_effect_enabled", SetEnabled),
    ("set_effect_type", SetType),
    ("set_effect_target", SetTarget),
    ("set_effect_param", SetParam),
];

pub(super) fn install(
    lua: &Lua,
    table: &Table,
    probe: &Arc<Mutex<MainStateProbe>>,
) -> mlua::Result<()> {
    for &(name, method) in METHODS {
        let probe = probe.clone();
        table.set(
            name,
            lua.create_function(move |_, args: (Value, Value, Value)| {
                let mut probe = probe
                    .lock()
                    .map_err(|_| mlua::Error::runtime("main_state probe lock poisoned"))?;
                if probe.inferring {
                    probe.runtime_calls += 1;
                    return Err(mlua::Error::runtime(
                        "chart records and mixer require runtime evaluation",
                    ));
                }
                if matches!(method, Supported | EqEnabled | Gain | Enabled | Type | Target | Param)
                    && let Some(dependencies) = &probe.load_dependencies
                {
                    dependencies
                        .lock()
                        .map_err(|_| mlua::Error::runtime("skin dependency tracker lock poisoned"))?
                        .mixer = Some((probe.mixer, probe.mixer_supported));
                }
                method.eval(Source::Load(&probe), &args.0, &args.1, &args.2)
            })?,
        )?;
    }
    Ok(())
}

pub(super) fn bind(lua: &Lua, table: &Table, slot: &Table) -> mlua::Result<()> {
    let factory: Function = lua
        .load(
            r#"return function(slot, operation, original)
        return function(a, b, c)
            local dispatch = slot[1]
            if dispatch ~= nil then return dispatch(operation, a, b, c) end
            return original(a, b, c)
        end
    end"#,
        )
        .set_name("bmz:play_audio_accessor")
        .eval()?;
    for (index, &(name, _)) in METHODS.iter().enumerate() {
        let original: Function = table.get(name)?;
        let accessor: Function = factory.call((slot.clone(), FIRST + index as u8, original))?;
        table.set(name, accessor)?;
    }
    Ok(())
}

pub(super) fn dispatch(
    op: u8,
    state: &dyn LuaMainState,
    events: &LuaRuntimeEvents,
    a: &Value,
    b: &Value,
    c: &Value,
) -> mlua::Result<Value> {
    let method = METHODS[usize::from(op - FIRST)].1;
    method.eval(Source::Runtime(state, events), a, b, c)
}

// LuaJ checkint accepts numeric strings and truncates fractions. Reject large
// indices before converting to usize so that they can never wrap into a slot.
fn integer(value: &Value) -> mlua::Result<i64> {
    let n = match value {
        Value::Integer(n) => return Ok(*n),
        Value::Number(n) => Some(*n),
        Value::String(s) => s.to_str()?.trim().parse::<f64>().ok(),
        _ => None,
    };
    n.filter(|v| v.is_finite())
        .map(|v| v as i64)
        .ok_or_else(|| mlua::Error::runtime("number expected"))
}

fn index(value: &Value) -> mlua::Result<usize> {
    Ok(usize::try_from(integer(value)?).unwrap_or(usize::MAX))
}

enum Source<'a> {
    Load(&'a MainStateProbe),
    Runtime(&'a dyn LuaMainState, &'a LuaRuntimeEvents),
}

impl Method {
    fn eval(self, source: Source<'_>, a: &Value, b: &Value, c: &Value) -> mlua::Result<Value> {
        // Record and capability reads don't need the frame's mixer lock.
        let mix = std::cell::LazyCell::new(|| match source {
            Source::Load(probe) => probe.mixer,
            Source::Runtime(state, events) => events.mixer().unwrap_or_else(|| state.mixer()),
        });
        let truthy = |v: &Value| !matches!(v, Value::Nil | Value::Boolean(false));
        let edit = |change| {
            Value::Boolean(match source {
                Source::Load(_) => false,
                Source::Runtime(_, events) => events.edit_mixer(*mix, change),
            })
        };
        let invalid = Value::Boolean(false);
        Ok(match self {
            Record(get) => match source {
                Source::Load(_) => Value::Nil,
                Source::Runtime(state, _) => state
                    .chart_records()
                    .and_then(get)
                    .map_or(Value::Nil, |n| Value::Integer(n.into())),
            },
            Supported => Value::Boolean(match source {
                Source::Load(probe) => probe.mixer_supported,
                Source::Runtime(state, _) => state.mixer_supported(),
            }),
            EqEnabled => Value::Boolean(mix.eq_enabled),
            Bands => Value::Integer(FREQUENCIES.len() as i64),
            Frequency => {
                FREQUENCIES.get(index(a)?).map_or(Value::Nil, |&hz| Value::Integer(hz.into()))
            }
            Gain => Value::Integer(mix.gains.get(index(a)?).copied().unwrap_or_default().into()),
            SetEqEnabled => edit(MixerEdit::Equalizer(truthy(a))),
            SetGain => {
                let band = index(a)?;
                if band >= mix.gains.len() {
                    return Ok(invalid);
                }
                // EqualizerControl uses Math.round(float), including ties toward +infinity.
                let db = lua_to_float(b) as f32;
                let gain = if db.is_finite() {
                    (f64::from(db) + 0.5).floor().clamp(-12., 12.) as i8
                } else {
                    0
                };
                edit(MixerEdit::Gain(band, gain))
            }
            Reset => edit(MixerEdit::ResetGains),
            Slots => Value::Integer(mix.slots.len() as i64),
            Enabled => Value::Boolean(mix.slots.get(index(a)?).is_some_and(|s| s.enabled)),
            Type => {
                mix.slots.get(index(a)?).map_or(Value::Nil, |s| Value::Integer(s.effect as i64))
            }
            Target => {
                mix.slots.get(index(a)?).map_or(Value::Nil, |s| Value::Integer(s.target as i64))
            }
            Param => {
                let (i, p) = (index(a)?, index(b)?);
                mix.slots
                    .get(i)
                    .and_then(|s| s.params.get(p))
                    .map_or(Value::Nil, |&v| Value::Integer(v.into()))
            }
            SetEnabled => {
                let i = index(a)?;
                if i >= mix.slots.len() {
                    return Ok(invalid);
                }
                edit(MixerEdit::Enabled(i, truthy(b)))
            }
            SetType => {
                let (i, ty) = (index(a)?, index(b)?);
                if i >= mix.slots.len() {
                    return Ok(invalid);
                }
                Effect::ALL.get(ty).map_or(invalid, |&t| edit(MixerEdit::Type(i, t)))
            }
            SetTarget => {
                let (i, bus) = (index(a)?, index(b)?);
                if i >= mix.slots.len() {
                    return Ok(invalid);
                }
                Bus::ALL.get(bus).map_or(invalid, |&t| edit(MixerEdit::Target(i, t)))
            }
            SetParam => {
                let (i, p) = (index(a)?, index(b)?);
                if mix.slots.get(i).is_none_or(|s| p >= s.params.len()) {
                    return Ok(invalid);
                }
                edit(MixerEdit::Param(i, p, integer(c)?.clamp(0, 100) as u8))
            }
        })
    }
}
