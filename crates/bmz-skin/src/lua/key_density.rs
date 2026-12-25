//! beatoraja key_log_* density, trend and repeated-key distribution factories.
//! Handles are opaque Lua userdata. Only the final adapters are callbacks.
use super::*;
use bmz_skin_document::SkinKeyLogFrame;
use mlua::{UserData, UserDataRef as Ref};

mod density;
mod registry;

use density::{Kind, Parameters};
use registry::{Distribution, Lanes, Registry};

#[derive(Clone, Copy)]
enum Source {
    Density(usize),
    Peak(usize),
    After(usize, usize, f64),
    Sample(usize, i32),
    Average(usize),
    Maximum(usize),
    Bin(usize, i32),
    Rate(usize, i32),
    BinPeak(usize),
}

impl UserData for Source {}
struct Trend(usize);
impl UserData for Trend {}
struct Renda(usize);
impl UserData for Renda {}

impl Source {
    fn density(self) -> mlua::Result<usize> {
        match self {
            Self::Density(id) => Ok(id),
            _ => Err(mlua::Error::runtime("key_log: expected a density")),
        }
    }

    fn read(self, reg: Option<&Registry>) -> f64 {
        let Some(reg) = reg else {
            return match self {
                Self::After(_, _, fallback) => fallback,
                Self::BinPeak(_) => 1.0,
                _ => 0.0,
            };
        };
        match self {
            Self::Density(i) => reg.densities[i].current,
            Self::Peak(i) => reg.densities[i].peak,
            Self::After(i, back, fallback) => reg.densities[i].after[back].unwrap_or(fallback),
            Self::Sample(i, n) => reg.trends[i].sample(n),
            Self::Average(i) => reg.trends[i].average(),
            Self::Maximum(i) => reg.trends[i].max,
            Self::Bin(i, n) => reg.rendas[i].bin(n) as f64,
            Self::Rate(i, n) => reg.rendas[i].bin(n) as f64 / reg.rendas[i].peak as f64,
            Self::BinPeak(i) => reg.rendas[i].peak as f64,
        }
    }

    fn getter<T: mlua::IntoLua>(
        self,
        lua: &Lua,
        probe: &Arc<Mutex<MainStateProbe>>,
        convert: impl Fn(f64, i64) -> T + Send + 'static,
    ) -> mlua::Result<Function> {
        key_log::snapshot_getter::<SkinKeyLogFrame, _>(lua, probe, move |lua, frame| {
            let reg = lua.app_data_ref::<Registry>();
            let value = self.read(frame.and(reg.as_deref()));
            convert(value, reg.as_deref().and_then(|r| r.bound_time).unwrap_or(0))
        })
    }
}

pub(super) fn update(lua: &Lua, state: &dyn LuaMainState) {
    if let Some(frame) = state.key_log()
        && let Some(mut reg) = lua.app_data_mut::<Registry>()
    {
        reg.update(frame);
    }
}

pub(super) struct Binding<'a> {
    lua: &'a Lua,
    time: Option<i64>,
    outer: Option<Box<Registry>>,
}

pub(super) fn bind<'a>(lua: &'a Lua, state: &dyn LuaMainState) -> Option<Binding<'a>> {
    let mut reg = lua.app_data_mut::<Registry>()?;
    let frame = state.key_log();
    let time = reg.bound_time;
    let mut outer = None;
    if let Some(frame) = frame {
        if time.is_some() && reg.needs_update(frame) {
            outer = Some(Box::new(reg.clone()));
        }
        reg.update(frame);
    }
    reg.bound_time = Some(frame.map_or_else(|| state.time_us_i64(), |frame| frame.now_us));
    Some(Binding { lua, time, outer })
}

impl Drop for Binding<'_> {
    fn drop(&mut self) {
        if let Some(mut reg) = self.lua.app_data_mut::<Registry>() {
            if let Some(outer) = self.outer.take() {
                reg.restore(*outer);
            }
            reg.bound_time = self.time;
        }
    }
}

fn register(
    lua: &Lua,
    f: impl FnOnce(&mut Registry) -> Result<usize, &'static str>,
) -> mlua::Result<usize> {
    if lua.app_data_ref::<Registry>().is_none() {
        lua.set_app_data(Registry::default());
    }
    f(&mut lua.app_data_mut::<Registry>().unwrap()).map_err(mlua::Error::runtime)
}

fn lanes(t: &Table) -> mlua::Result<Lanes> {
    Ok(Lanes {
        side: t.get::<Option<i32>>("side")?.unwrap_or_default(),
        offset: t.get::<Option<i32>>("offset")?.unwrap_or(-1),
    })
}

fn finite(value: f64) -> mlua::Result<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(mlua::Error::runtime("key_log: expected a finite number"))
    }
}

fn micros(t: &Table, key: &str, default: f64) -> mlua::Result<i64> {
    let value = t.get::<Option<f64>>(key)?.unwrap_or(default);
    Ok((finite(value * 1000.0)? as i64).max(1))
}

pub(super) fn install(
    lua: &Lua,
    table: &Table,
    probe: &Arc<Mutex<MainStateProbe>>,
) -> mlua::Result<()> {
    table.set(
        "key_log_density",
        lua.create_function(|lua, t: Table| {
            let kind = match t.get::<Option<String>>("kind")?.as_deref() {
                None | Some("instant") => Kind::Instant,
                Some("smooth") => Kind::Smooth,
                Some("corrected") => Kind::Corrected,
                _ => return Err(mlua::Error::runtime("key_log_density: invalid kind")),
            };
            let params = Parameters {
                lanes: lanes(&t)?,
                kind,
                tau: micros(&t, "tau_ms", 1000.0)?,
                delay: micros(&t, "delay_ms", 2000.0)?,
            };
            register(lua, |reg| reg.density(params)).map(Source::Density)
        })?,
    )?;
    table.set(
        "key_log_density_peak",
        lua.create_function(|_, density: Ref<Source>| density.density().map(Source::Peak))?,
    )?;
    table.set(
        "key_log_density_after_press",
        lua.create_function(|_, (d, back, fallback): (Ref<Source>, i32, Option<f64>)| {
            Ok(Source::After(
                d.density()?,
                usize::from(back != 0),
                finite(fallback.unwrap_or(0.0))?,
            ))
        })?,
    )?;
    table.set(
        "key_log_trend",
        lua.create_function(|lua, t: Table| {
            let source = t.get::<Ref<Source>>("density")?.density()?;
            let size = t.get::<Option<i32>>("samples")?.unwrap_or(580).max(1) as usize;
            let interval = micros(&t, "interval_ms", 16.666)?;
            register(lua, |reg| reg.trend(source, interval, size)).map(Trend)
        })?,
    )?;
    table.set(
        "key_log_trend_sample",
        lua.create_function(|_, (trend, i): (Ref<Trend>, i32)| Ok(Source::Sample(trend.0, i)))?,
    )?;
    table.set(
        "key_log_trend_avg",
        lua.create_function(|_, t: Ref<Trend>| Ok(Source::Average(t.0)))?,
    )?;
    table.set(
        "key_log_trend_max",
        lua.create_function(|_, t: Ref<Trend>| Ok(Source::Maximum(t.0)))?,
    )?;
    table.set(
        "key_log_trend_size",
        lua.create_function(|lua, t: Ref<Trend>| {
            Ok(lua.app_data_ref::<Registry>().unwrap().trends[t.0].size())
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_trend_max_updated",
        lua.create_function(move |lua, t: Ref<Trend>| {
            let index = t.0;
            key_log::snapshot_getter::<SkinKeyLogFrame, _>(lua, &p, move |lua, frame| {
                frame.is_some() && lua.app_data_ref::<Registry>().unwrap().trends[index].updated
            })
        })?,
    )?;
    table.set(
        "key_log_renda",
        lua.create_function(|lua, t: Table| {
            // Check the Lua value before integer conversion truncates e.g. -0.5 to 0.
            let min = t.get::<Option<f64>>("min")?.unwrap_or(1.0);
            if !(0.0..f64::from(i32::MAX)).contains(&min) {
                return Err(mlua::Error::runtime("key_log_renda: invalid min"));
            }
            let min = min as i32;
            let params = Distribution {
                lanes: lanes(&t)?,
                min,
                max: t.get::<Option<i32>>("max")?.unwrap_or(10).max(min + 1),
                fineness: t.get::<Option<i32>>("fineness")?.unwrap_or(5).max(1),
            };
            register(lua, |reg| reg.renda(params)).map(Renda)
        })?,
    )?;
    table.set(
        "key_log_renda_bin",
        lua.create_function(|_, (r, i): (Ref<Renda>, i32)| Ok(Source::Bin(r.0, i)))?,
    )?;
    table.set(
        "key_log_renda_rate",
        lua.create_function(|_, (r, i): (Ref<Renda>, i32)| Ok(Source::Rate(r.0, i)))?,
    )?;
    table.set(
        "key_log_renda_peak",
        lua.create_function(|_, r: Ref<Renda>| Ok(Source::BinPeak(r.0)))?,
    )?;
    table.set(
        "key_log_renda_size",
        lua.create_function(|lua, r: Ref<Renda>| {
            Ok(lua.app_data_ref::<Registry>().unwrap().rendas[r.0].size())
        })?,
    )?;
    install_adapters(lua, table, probe)
}

#[test]
fn key_log_renda_rejects_negative_min_without_rejecting_zero() -> mlua::Result<()> {
    let lua = Lua::new();
    let table = lua.create_table()?;
    install(&lua, &table, &Arc::new(Mutex::new(MainStateProbe::default())))?;
    lua.globals().set("s", table)?;
    lua.load(
        r#"
        for _, min in ipairs({-0.5, -1, -2147483648, 2147483647, math.huge, 0/0}) do
            local ok, err = pcall(s.key_log_renda, {min=min})
            assert(not ok and string.find(tostring(err), "invalid min"))
        end
        assert(s.key_log_renda_size(s.key_log_renda{min=0}) == 51)
        assert(s.key_log_renda_size(s.key_log_renda{}) == 46)
    "#,
    )
    .exec()
}

fn install_adapters(
    lua: &Lua,
    table: &Table,
    probe: &Arc<Mutex<MainStateProbe>>,
) -> mlua::Result<()> {
    let p = probe.clone();
    type FloatArgs = (Ref<Source>, Option<f64>, Option<f64>, Option<f64>);
    table.set(
        "key_log_float",
        lua.create_function(move |lua, (source, scale, bias, floor): FloatArgs| {
            let scale = finite(scale.unwrap_or(1.0))?;
            let bias = finite(bias.unwrap_or_default())?;
            let floor = finite(floor.unwrap_or(f32::MIN as f64))?;
            source.getter(lua, &p, move |value, _| {
                ((value + bias) * scale).max(floor).clamp(f32::MIN as f64, f32::MAX as f64) as f32
            })
        })?,
    )?;
    let p = probe.clone();
    type IntArgs = (Ref<Source>, Option<String>, Option<i32>);
    table.set(
        "key_log_int",
        lua.create_function(move |lua, (source, part, digits): IntArgs| {
            let fraction = match part.as_deref() {
                None | Some("int") => false,
                Some("frac") => true,
                _ => return Err(mlua::Error::runtime("key_log_int: invalid part")),
            };
            let unit = 10_f64.powi(digits.unwrap_or(2));
            source.getter(lua, &p, move |value, _| {
                let whole = value.floor();
                if fraction { ((value - whole) * unit).floor() as i32 } else { whole as i32 }
            })
        })?,
    )?;
    let p = probe.clone();
    table.set(
        "key_log_value_timer",
        lua.create_function(move |lua, (source, ms, bias): (Ref<Source>, f64, Option<f64>)| {
            let factor = finite(ms * 1000.0)?;
            let bias = finite(bias.unwrap_or_default())?;
            source.getter(lua, &p, move |value, now| {
                now.saturating_sub(((value + bias) * factor) as i64)
            })
        })?,
    )?;
    Ok(())
}
