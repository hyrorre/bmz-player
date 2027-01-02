use super::*;

// Inspect the vendored Lua 5.4 VM’s own stripped dumps (ldump.c, lopcodes.h).
// Only instruction vectors, constants and upvalue descriptors are used.
// Never load bytes supplied by a skin. Unknown formats stay in Lua.
const LOADI: u8 = 1;
const LOADF: u8 = 2;
const LOADK: u8 = 3;
const GETUPVAL: u8 = 9;
const SETUPVAL: u8 = 10;
const SETTABUP: u8 = 15;
const GETTABUP: u8 = 11;
const GETTABLE: u8 = 12;
const GETI: u8 = 13;
const GETFIELD: u8 = 14;
const SETFIELD: u8 = 18;
const NEWTABLE: u8 = 19;
const CLOSURE: u8 = 79;
const CALL: u8 = 68;
const TAILCALL: u8 = 69;

fn read_size(input: &mut &[u8]) -> Option<usize> {
    let mut value = 0usize;
    loop {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value = value.checked_mul(128)?.checked_add(usize::from(byte & 127))?;
        if byte & 128 != 0 {
            return Some(value);
        }
    }
}

// Capture the sandbox's functions before the skin can alias or replace them.
// Match their identities, not field names such as "insert" on arbitrary objects.
struct TableWriters {
    first: [Function; 5],
    move_fn: Function,
}

pub(in crate::lua) fn remember_table_writers(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    let table = globals.raw_get::<Table>("table")?;
    lua.set_app_data(TableWriters {
        first: [
            globals.raw_get("rawset")?,
            globals.raw_get("setmetatable")?,
            table.raw_get("insert")?,
            table.raw_get("remove")?,
            table.raw_get("sort")?,
        ],
        move_fn: table.raw_get("move")?,
    });
    Ok(())
}

pub(in crate::lua) struct CallbackShape {
    ops: Vec<u8>,
    refs: References,
    words: Vec<u32>,
    args: bool,
    nested_effects: bool,
    captures: Vec<(String, Value, mlua::LightUserData)>,
    shared: bool,
    panel: bool,
    keys: Vec<String>,
}

impl CallbackShape {
    pub(in crate::lua) fn inspect(lua: &Lua, function: &Function) -> Option<Self> {
        if function.info().what != "Lua" {
            return None;
        }
        let bytes = function.dump(true);
        if !bytes.starts_with(b"\x1bLua\x54\0") || bytes.get(12..15)? != [4, 8, 8] {
            return None;
        }
        // Header (31 bytes), upvalue count, omitted source, first/last line.
        let count = *bytes.get(31)?;
        let mut input = bytes.get(32..)?;
        if read_size(&mut input)? != 0 {
            return None;
        }
        read_size(&mut input)?;
        read_size(&mut input)?;
        let args = *input.first()? != 0 || *input.get(1)? != 0;
        input = input.get(3..)?;
        let len = read_size(&mut input)?.checked_mul(4)?;
        let words: Vec<u32> = input
            .get(..len)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_ne_bytes(*word))
            .collect();
        let ops: Vec<_> = words.iter().map(|word| (word & 127) as u8).collect();
        input = input.get(len..)?;
        let mut keys = Vec::new();
        let mut numeric_keys = ops.contains(&GETTABLE).then(BTreeMap::new);
        for index in 0..read_size(&mut input)? {
            let (&tag, rest) = input.split_first()?;
            input = rest;
            keys.push(String::new());
            match tag {
                0 | 1 | 17 => {} // nil, false, true
                3 | 19 => {
                    if let Some(numbers) = &mut numeric_keys {
                        let bytes = input.get(..8)?.try_into().ok()?;
                        let value = if tag == 3 {
                            Value::Integer(i64::from_ne_bytes(bytes))
                        } else {
                            Value::Number(f64::from_ne_bytes(bytes))
                        };
                        numbers.insert(index, value);
                    }
                    input = input.get(8..)?;
                }
                4 | 20 => {
                    let size = read_size(&mut input)?.checked_sub(1)?;
                    let value = input.get(..size)?;
                    if size <= 128
                        && let Ok(key) = std::str::from_utf8(value)
                    {
                        *keys.last_mut()? = key.to_owned();
                    }
                    input = input.get(size..)?;
                }
                _ => return None,
            }
        }
        // SAFETY: the helper reads a single bounded upvalue in its call frame.
        let get = unsafe { lua.create_c_function(get_probe_upvalue).ok()? };
        let captures: Vec<(String, Value, mlua::LightUserData)> = (1..=count)
            .map(|i| get.call::<(String, Value, mlua::LightUserData)>((function.clone(), i)).ok())
            .collect::<Option<_>>()?;
        // Lua 5.4 stores three bytes per upvalue descriptor followed by
        // nested prototypes. Recognize a single read-only pcall closure.
        // Leave other nested functions to the runtime VM.
        let nested_effects = if words.iter().any(|word| (word & 127) as u8 == CLOSURE) {
            let size = read_size(&mut input)?.checked_mul(3)?;
            input = input.get(size..)?;
            if read_size(&mut input)? != 1 || read_size(&mut input)? != 0 {
                true
            } else {
                read_size(&mut input)?;
                read_size(&mut input)?;
                input = input.get(3..)?;
                let len = read_size(&mut input)?.checked_mul(4)?;
                let child = input
                    .get(..len)?
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|w| (u32::from_ne_bytes(*w) & 127) as u8)
                    .collect::<Vec<_>>();
                // WMII protects a single text lookup with pcall. Do not
                // infer children that branch or load any additional state.
                input = input.get(len..)?;
                !keys.iter().any(|key| key == "pcall")
                    || !matches!(child.as_slice(), [GETTABUP, 1, TAILCALL, 70, 71])
                    || read_size(&mut input)? != 1
                    || input.first()? != &4 // short string
                    || { input = input.get(1..)?; read_size(&mut input)? != 5 || !input.starts_with(b"text") }
                    || {
                        // The sole child upvalue must refer to a parent
                        // upvalue with the actual host property getter.
                        input = input.get(4..)?;
                        let getter = lua.named_registry_value::<Function>("bmz_text").ok()?;
                        read_size(&mut input)? != 1 || *input.first()? != 0
                            || captures.get(*input.get(1)? as usize).and_then(|c| c.1.as_table()).and_then(|t| t.raw_get::<Function>("text").ok()).as_ref() != Some(&getter)
                    }
            }
        } else {
            false
        };
        let mut shape = Self {
            ops,
            words,
            args,
            captures,
            shared: false,
            panel: false,
            keys,
            nested_effects,
            refs: References::default(),
        };
        shape.refs = shape.references(lua, numeric_keys.as_ref());
        shape.shared = match lua.app_data_ref::<CallbackWrites>() {
            Some(writes) => writes.dependent.contains(&(function.to_pointer() as usize)),
            // timer_util observers can be created before the root is available.
            None => shape.captures.iter().any(|(_, v, _)| matches!(v, Value::Boolean(_))),
        };
        shape.panel = shape.uses("Expand_op")
            || shape.captures("result_mode")
            || lua
                .app_data_ref::<CallbackWrites>()
                .is_some_and(|w| w.panel.contains(&(function.to_pointer() as usize)));
        Some(shape)
    }

    pub(in crate::lua) fn uses(&self, key: &str) -> bool {
        self.keys.iter().any(|name| name == key)
    }

    pub(in crate::lua) fn captures(&self, key: &str) -> bool {
        self.captures.iter().any(|(name, _, _)| name == key)
    }

    pub(in crate::lua) fn config_guard_is_off(&self, lua: &Lua, key: &str) -> bool {
        self.captures.iter().any(|(name, value, _)| {
            name == key
                && value.as_function().is_some_and(|guard| {
                    infer_config_or_panel_constant_draw(lua, guard, false).as_deref()
                        == Some("number(0) < 0")
                })
        })
    }

    pub(in crate::lua) fn only_environment(&self) -> bool {
        !self.args && self.captures.len() == 1 && self.captures("_ENV")
    }

    pub(in crate::lua) fn direct_gauge(&self, getter: Option<&Function>) -> bool {
        getter.is_some_and(|getter| self.refs.functions.iter().any(|(_, f)| f == getter))
            && matches!(
                self.ops.as_slice(),
                [GETTABUP, TAILCALL, 70, 71] | [GETTABUP, GETFIELD, TAILCALL, 70, 71]
            )
    }

    pub(in crate::lua) fn simple_observer(&self) -> bool {
        // Global/field reads, optional NOT, return.
        self.only_environment() && self.ops.iter().all(|op| matches!(op, 11 | 14 | 51 | 70..=72))
    }

    pub(in crate::lua) fn panel_assignment(&self, global: bool) -> bool {
        !self.args
            && self.captures.len() == 1
            && if global {
                self.captures("_ENV") && matches!(self.ops.as_slice(), [SETTABUP, 71])
            } else {
                self.captures("result_mode") && matches!(self.ops.as_slice(), [1, SETUPVAL, 71])
            }
    }

    pub(in crate::lua) fn calls_function(&self) -> bool {
        self.ops.iter().any(|op| matches!(*op, CALL | TAILCALL))
    }

    pub(in crate::lua) fn writes_state(&self) -> bool {
        if self.refs.native_write {
            return true;
        }
        // Except for contiguous literal table constructors (WMII rank
        // constants), never assume a register is still a fresh table after
        // a call, branch, loop, or another operation.
        let mut literal = None;
        for (&op, &word) in self.ops.iter().zip(&self.words) {
            let register = (word >> 7) & 255;
            match op {
                NEWTABLE => literal = Some(register),
                82 => {} // EXTRAARG
                SETFIELD if literal == Some(register) && word & (1 << 15) != 0 => {}
                SETUPVAL | SETTABUP..=SETFIELD => return true,
                _ => literal = None,
            }
        }
        false
    }

    pub(in crate::lua) fn select_score_guard(&self) -> bool {
        matches!(self.ops.as_slice(), [GETTABUP | GETUPVAL, 72, 71])
            && (self.uses("flag_score") || self.captures("flag_score"))
    }

    // Luxe Flat guards the matching destination with the inverse of
    // the no-chart branch. Only its ratio is used while it is visible.
    pub(in crate::lua) fn select_chart_ratio(&self) -> bool {
        !self.nested_effects
            && !self.refs.native_write
            && self.captures("flg")
            && self.uses("timer_nochart")
            && self.uses("set_timer")
            && self.uses("floor")
            && self
                .captures
                .iter()
                .all(|(name, _, _)| matches!(name.as_str(), "flg" | "_ENV" | "main_state"))
            && self.ops.iter().all(|op| !(SETTABUP..=SETFIELD).contains(op))
    }

    pub(in crate::lua) fn select_rank_update(&self) -> bool {
        !self.args
            && !self.nested_effects
            && !self.refs.native_write
            && self.captures("rank_plus")
            && self.captures("scorerate")
            && self.captures.iter().all(|(name, _, _)| {
                matches!(
                    name.as_str(),
                    "rank_plus"
                        | "score"
                        | "maxscore"
                        | "scorerate"
                        | "rivalscore"
                        | "rival_scorerate"
                        | "main_state"
                        | "_ENV"
                )
            })
            && self
                .keys
                .iter()
                .all(|key| matches!(key.as_str(), "" | "main_state" | "math" | "ceil" | "number"))
            && self.ops.iter().all(|op| !(SETTABUP..=SETFIELD).contains(op))
    }

    pub(in crate::lua) fn keybeam_tracker(&self) -> bool {
        !self.writes_state()
            && !self.nested_effects
            && self.captures("update")
            && self.captures("active")
            && self.captures("fade_start_time")
    }

    // These trackers deliberately maintain input history. Their paired
    // declarative implementations advance the same state in the renderer.
    pub(in crate::lua) fn tracker(&self, id: Option<&str>) -> bool {
        !self.writes_state()
            && self.captures("update")
            && match id {
                Some("val-hits-per-sec") => self.captures("cached_hits_per_sec"),
                Some(id) if id.starts_with("keylogger-") => {
                    self.captures("event")
                        || self.captures("graph_count_for_kinds")
                        || self.captures("graph_value_token_at")
                }
                Some(id) if id.starts_with("key-beam-") => {
                    self.captures("fade_start_time")
                        && self.captures("active")
                        && self.captures("lane")
                }
                _ => false,
            }
    }

    // Only destination draws are inferred across every panel. Other
    // consumers must see the panel selected when the callback actually runs.
    pub(in crate::lua) fn needs_runtime(&self) -> bool {
        self.panel || self.needs_draw_runtime()
    }

    pub(in crate::lua) fn indirect_panel(&self, lua: &Lua) -> bool {
        self.panel
            && !self.captures("result_mode")
            && lua.globals().raw_get("Expand_op").ok().and_then(lua_result_panel_value).is_none()
    }

    pub(in crate::lua) fn needs_draw_runtime(&self) -> bool {
        self.writes_state()
            // main_state.float exists only in the clean runtime VM. A
            // protected call in the probe would always use the fallback.
            || self.uses("float")
            || self.uses("is_gauge_iidx")
            || (self.uses("CUSTOMS") && !self.simple_observer())
            || self.shared
            || self.nested_effects
    }

    fn only_write(&self, name: &str) -> bool {
        if self.refs.native_write {
            return false;
        }
        let mut writes = self
            .ops
            .iter()
            .enumerate()
            .filter(|(_, op)| matches!(**op, SETUPVAL | SETTABUP..=SETFIELD));
        let Some((i, &SETUPVAL)) = writes.next() else { return false };
        let index = ((self.words[i] >> 16) & 255) as usize;
        writes.next().is_none() && self.captures.get(index).is_some_and(|c| c.0 == name)
    }

    pub(in crate::lua) fn private_clock(&self) -> bool {
        self.only_write("start_time")
            && !self.nested_effects
            && !self.shared
            && self.uses("clock")
            && !self.uses("CUSTOMS")
            && !self.uses("is_gauge_iidx")
            && self.captures.iter().all(|(name, value, _)| {
                matches!(name.as_str(), "start_time" | "_ENV" | "main_state" | "ops")
                    || matches!(value, Value::Integer(_) | Value::Number(_))
            })
    }

    pub(in crate::lua) fn value_id_matches(&self, id: &str) -> bool {
        match id {
            "threshold-num" | "threshold_num" | "fs-threshold" => self.captures("FS_THRESHOLD"),
            "Graph_Totalfastslow_Fast" => self.simple_observer() && self.uses("Graphnumber_Fast"),
            "Graph_Totalfastslow_Slow" => self.simple_observer() && self.uses("Graphnumber_Slow"),
            "Number_Info_Level_Insane" => {
                self.simple_observer() && self.uses("Number_Level_Intable")
            }
            "adjusted-rate-num"
            | "adjusted_rate_num"
            | "adjusted-rate-adot-num"
            | "adjusted_rate_adot_num" => {
                self.uses("event_index") && self.uses("option") && self.uses("number")
            }
            "adjustedcover" | "adjusted-cover" | "adjusted_cover" => {
                self.uses("event_index") && self.uses("number")
            }
            "courseClearRate" | "course-clear-rate" | "course_clear_rate" => {
                self.calls_function() && self.captures("calculate_clear_rate")
            }
            id if id.starts_with("val-gauge-") => {
                self.calls_function() && (self.captures("runtime") || self.uses("gauge"))
            }
            _ => self.calls_function(),
        }
    }

    // Resolve simple global and table reads without running __index handlers.
    // The operands are those of GETTABUP A B C / GETFIELD A B C (Lua 5.4).
    pub(in crate::lua) fn helpers(&self) -> impl Iterator<Item = Function> + '_ {
        self.captures
            .iter()
            .filter_map(|(_, v, _)| v.as_function().cloned())
            .chain(self.refs.functions.iter().map(|(_, f)| f.clone()))
            .filter(|f| f.info().what == "Lua")
    }

    fn references(&self, lua: &Lua, numeric_keys: Option<&BTreeMap<usize, Value>>) -> References {
        let mut refs = References::default();
        let writers = lua.app_data_ref::<TableWriters>();
        let mut registers = BTreeMap::<u32, Value>::new();
        let indexed = numeric_keys.is_some();
        let mut pending_writer = false;
        let mut branch = false;
        let mut may_alias = false;
        for (&op, &word) in self.ops.iter().zip(&self.words) {
            let a = (word >> 7) & 255;
            let b = (word >> 16) & 255;
            let c = word >> 24;
            let captured = || self.captures.get(b as usize).map(|v| &v.1);
            let loaded = match op {
                0 => registers.get(&b).cloned(),
                // Lua 5.4 biases sBx by 65535. Integral floats are the
                // same table keys as their integer equivalents.
                LOADI | LOADF if indexed => Some(Value::Integer(i64::from(word >> 15) - 0xffff)),
                LOADK if indexed => {
                    let index = (word >> 15) as usize;
                    numeric_keys.and_then(|keys| keys.get(&index).cloned()).or_else(|| {
                        let key = self.keys.get(index).filter(|key| !key.is_empty())?;
                        lua.create_string(key).ok().map(Value::String)
                    })
                }
                GETUPVAL => captured().cloned(),
                GETTABLE => registers
                    .get(&b)
                    .and_then(Value::as_table)
                    .and_then(|table| table.raw_get::<Value>(registers.get(&c)?.clone()).ok()),
                GETTABUP | GETFIELD | 20 => {
                    let table = if op == GETTABUP { captured() } else { registers.get(&b) }
                        .and_then(Value::as_table)
                        .cloned();
                    if op == 20 {
                        // SELF puts the receiver in the first argument slot.
                        if let Some(t) = &table {
                            registers.insert(a + 1, Value::Table(t.clone()));
                        } else {
                            registers.remove(&(a + 1));
                        }
                    }
                    let key = self.keys.get(c as usize).map_or("", String::as_str);
                    let value = table.and_then(|t| t.raw_get::<Value>(key).ok());
                    // Each access matters. A host API call does not imply
                    // that a same-named field in another table is immutable.
                    if !matches!(&value, Some(Value::Function(f)) if f.info().what == "C") {
                        refs.fields.insert(key.to_owned());
                    }
                    if let Some(Value::Function(f)) = &value {
                        refs.functions.push((key.to_owned(), f.clone()));
                    }
                    value
                }
                CALL | TAILCALL => {
                    // A branch can overwrite the writer or its argument before
                    // this call. A later, unrelated loop cannot change either.
                    if branch && pending_writer {
                        refs.native_write = true;
                        refs.indirect_write = true;
                        may_alias = true;
                    }
                    refs.record_call(&registers, a, b, writers.as_ref().map(|w| &w.move_fn));
                    registers.retain(|&register, _| register < a);
                    pending_writer = pending_writer && registers.values().any(Value::is_function);
                    None
                }
                GETI => registers
                    .get(&b)
                    .and_then(Value::as_table)
                    .and_then(|t| t.raw_get::<Value>(c).ok()),
                SETTABUP => {
                    if let Some((name, Value::Table(table), _)) = self.captures.get(a as usize)
                        && name != "_ENV"
                    {
                        refs.modified.insert(table.to_pointer() as usize);
                    }
                    continue;
                }
                16..=SETFIELD => {
                    if let Some(Value::Table(table)) = registers.get(&a) {
                        let targets =
                            if op == SETFIELD { &mut refs.modified } else { &mut refs.written };
                        targets.insert(table.to_pointer() as usize);
                        may_alias |= op != SETFIELD;
                    } else {
                        refs.indirect_write = true;
                        may_alias = true;
                    }
                    continue;
                }
                56 | 73..=77 => {
                    branch = true;
                    continue;
                }
                SETUPVAL | 57..=67 => continue,
                _ => None,
            };
            // Indexed helpers can call writers too. Do not assume a field name
            // for optimizations that require a specific host function.
            if matches!(op, GETTABLE | GETI)
                && let Some(Value::Function(f)) = &loaded
            {
                refs.functions.push((String::new(), f.clone()));
            }
            // Only known table writers need a function register. Keep known
            // keys too, so table[key] aliases resolve like table.remove.
            let tracked = loaded.filter(|value| match value {
                Value::Table(table) => {
                    refs.read.insert(table.to_pointer() as usize);
                    true
                }
                Value::Function(f) => {
                    let writer =
                        writers.as_ref().is_some_and(|w| w.first.contains(f) || f == &w.move_fn);
                    pending_writer |= writer;
                    writer
                }
                Value::String(_) | Value::Integer(_) | Value::Number(_) => indexed,
                _ => false,
            });
            if let Some(value) = tracked {
                registers.insert(a, value);
            } else {
                registers.remove(&a);
            }
        }
        // A branch can assign either of two table identities to the
        // same register. Retain both possible targets for stateful writes.
        if branch && may_alias {
            refs.written.extend(&refs.read);
            refs.passed.extend(&refs.read);
        }
        refs
    }

    pub(in crate::lua) fn simple_toggle(&self, lua: &Lua) -> bool {
        if !self.only_environment() || !self.uses("CUSTOMS") {
            return false;
        }
        if !self.calls_function() {
            return self.toggle_body(lua);
        }
        // Some skins put the two inversions in a shared CUSTOMS method.
        let functions = &self.refs.functions;
        matches!(self.ops.as_slice(), [GETTABUP, GETFIELD, TAILCALL, 70, 71])
            && functions.len() == 1
            && Self::inspect(lua, &functions[0].1).is_some_and(|s| s.toggle_body(lua))
    }

    fn toggle_body(&self, lua: &Lua) -> bool {
        let Ok(customs) = lua.globals().raw_get::<Table>("CUSTOMS") else { return false };
        !self.args && self.captures.len() == 1
            && self.ops.contains(&51) // NOT
            && self.ops.iter().all(|&op| matches!(op, GETTABUP | GETFIELD | SETFIELD | SETTABUP | 51 | 71))
            && if self.captures("_ENV") {
                self.uses("CUSTOMS") && !self.ops.contains(&SETTABUP)
                    && self.keys.iter().all(|k| k == "CUSTOMS" || matches!(customs.raw_get::<Value>(k.as_str()), Ok(Value::Boolean(_))))
            } else {
                self.captures[0].1.as_table() == Some(&customs)
                    && !self.ops.contains(&GETFIELD) && !self.ops.contains(&SETFIELD)
                    && self.keys.iter().all(|k| matches!(customs.raw_get::<Value>(k.as_str()), Ok(Value::Boolean(_))))
            }
    }

    pub(in crate::lua) fn can_capture_audio(&self, lua: &Lua) -> bool {
        if self.args || self.shared && lua.app_data_ref::<CallbackWrites>().is_some() {
            return false;
        }
        let guarded = self.captures.iter().any(|(name, value, _)| {
            (name == "called" || name.starts_with("was_called_"))
                && matches!(value, Value::Boolean(false))
                && self.only_write(name)
        });
        if guarded
            && (!self.ops.starts_with(&[GETUPVAL, 66, 56, 7, SETUPVAL])
                || !self.guard_covers_action()
                || ((self.words[0] >> 16) & 255) != ((self.words[4] >> 16) & 255))
        {
            return false;
        }
        self.audio_body(lua, guarded, &mut 12)
    }

    fn guard_covers_action(&self) -> bool {
        // Lua 5.4 JMP is a signed 25-bit offset from the next instruction.
        let target = 3 + (self.words[2] >> 7) as i32 - 0xff_ffff;
        target >= 5
            && self.ops.get(target as usize..).is_some_and(|tail| matches!(tail, [71] | [70]))
    }

    fn audio_body(&self, lua: &Lua, guarded: bool, remaining: &mut usize) -> bool {
        if *remaining == 0 || self.refs.native_write {
            return false;
        }
        *remaining -= 1;
        let body = if guarded { &self.ops[5..] } else { &self.ops[..] };
        if body.iter().any(|&op| matches!(op, SETUPVAL | SETTABUP..=SETFIELD | 56..=67 | 79)) {
            return false;
        }
        let functions = &self.refs.functions;
        // Require a resolved callee for each call, including nested helpers.
        !functions.is_empty()
            && functions.len() == body.iter().filter(|&&op| matches!(op, CALL | TAILCALL)).count()
            && functions.iter().all(|(key, f)| {
                if f.info().what == "C" {
                    matches!(
                        key.as_str(),
                        "audio_play" | "audio_loop" | "audio_stop" | "volume_sys" | "get_path"
                    )
                } else {
                    Self::inspect(lua, f).is_some_and(|s| s.audio_body(lua, false, remaining))
                }
            })
    }
}

#[derive(Default)]
struct References {
    functions: Vec<(String, Function)>,
    fields: BTreeSet<String>,
    read: BTreeSet<usize>,
    written: BTreeSet<usize>,
    modified: BTreeSet<usize>,
    passed: BTreeSet<usize>,
    indirect_write: bool,
    native_write: bool,
}

impl References {
    fn record_call(
        &mut self,
        registers: &BTreeMap<u32, Value>,
        a: u32,
        b: u32,
        move_fn: Option<&Function>,
    ) {
        // Lua CALL has the function in R[A], then B-1 arguments (B=0 is open).
        let mut args = registers.range(a + 1..if b == 0 { 256 } else { a + b });
        let tables =
            args.clone().filter_map(|(_, v)| v.as_table().map(|t| t.to_pointer() as usize));
        self.passed.extend(tables.clone());
        if let Some(Value::Function(f)) = registers.get(&a) {
            self.native_write = true;
            // table.move writes to its fifth argument, defaulting to the source.
            if Some(f) == move_fn && (b == 0 || b >= 6) {
                if let Some(Value::Table(t)) = registers.get(&(a + 5)) {
                    self.written.insert(t.to_pointer() as usize);
                    return;
                }
                self.indirect_write = true;
            }
            if let Some(Value::Table(t)) = registers.get(&(a + 1)) {
                self.written.insert(t.to_pointer() as usize);
            } else {
                self.indirect_write = true;
            }
        } else if args.any(|(_, v)| v.is_function()) {
            // A wrapper such as pcall can forward the writer and its arguments.
            self.native_write = true;
            self.indirect_write = true;
            self.written.extend(tables);
        }
    }
}

#[derive(Default)]
struct CallbackWrites {
    cells: BTreeSet<usize>,
    owners: BTreeMap<usize, usize>,
    fields: BTreeSet<String>,
    tables: BTreeSet<usize>,
    modified: BTreeSet<usize>,
    globals: BTreeSet<String>,
    dependent: BTreeSet<usize>,
    panel: BTreeSet<usize>,
}

impl CallbackWrites {
    fn record(&mut self, shape: &CallbackShape) {
        for (_, _, cell) in &shape.captures {
            *self.owners.entry(cell.0 as usize).or_default() += 1;
        }
        if shape.nested_effects {
            // A child closure can only close over the parent's locals and
            // upvalues. Conservatively protect those cells and their aliases.
            for (_, value, cell) in &shape.captures {
                self.cells.insert(cell.0 as usize);
                if let Value::Table(t) = value {
                    self.tables.insert(t.to_pointer() as usize);
                }
            }
        }
        if !shape.writes_state() {
            return;
        }
        self.tables.extend(&shape.refs.written);
        self.modified.extend(&shape.refs.modified);

        for (&op, &word) in shape.ops.iter().zip(&shape.words) {
            let b = ((word >> 16) & 255) as usize;
            if op == SETUPVAL
                && let Some((name, _, cell)) = shape.captures.get(b)
                && name != "result_mode"
            {
                self.cells.insert(cell.0 as usize);
            }
            if op == SETTABUP
                && let Some((name, _, _)) = shape.captures.get(((word >> 7) & 255) as usize)
            {
                if name == "_ENV" {
                    if let Some(key) = shape.keys.get(b)
                        && key != "Expand_op"
                    {
                        self.globals.insert(key.clone());
                    }
                } else if let Some(key) = shape.keys.get(b) {
                    self.fields.insert(key.clone());
                }
            }
            // Field names also connect aliases of nested/global tables, and
            // writes performed in helpers that receive a table as an argument.
            if op == SETFIELD
                && let Some(key) = shape.keys.get(b)
            {
                self.fields.insert(key.clone());
            }
        }
    }

    fn reads_shared(&self, shape: &CallbackShape) -> bool {
        if shape.captures.iter().any(|(name, v, cell)| {
            let id = cell.0 as usize;
            let private = self.owners.get(&id) == Some(&1)
                && (name == "start_time" || name == "called" || name.starts_with("was_called_"));
            (self.cells.contains(&id) && !private)
                || v.as_table().is_some_and(|t| self.tables.contains(&(t.to_pointer() as usize)))
        }) || shape.keys.iter().any(|key| self.globals.contains(key))
        {
            return true;
        }
        let refs = &shape.refs;
        // A write to a named field also affects whole-table reads (next,
        // pairs, length, or an argument), but not unrelated named fields.
        !refs.read.is_disjoint(&self.tables)
            || !refs.fields.is_disjoint(&self.fields)
            || !refs.passed.is_disjoint(&self.modified)
            || (shape.ops.iter().any(|op| matches!(*op, GETTABLE | GETI | 52))
                && !refs.read.is_disjoint(&self.modified))
    }
}

#[derive(Default)]
struct ProvisionalObservers(Vec<(i32, Function)>);

pub(in crate::lua) fn remember_observer(lua: &Lua, id: i32, f: &Function) -> mlua::Result<()> {
    if lua.app_data_ref::<ProvisionalObservers>().is_none() {
        lua.set_app_data(ProvisionalObservers::default());
    }
    let mut observers = lua
        .app_data_mut::<ProvisionalObservers>()
        .ok_or_else(|| mlua::Error::runtime("missing observer list"))?;
    if observers.0.len() >= LUA_MAX_TABLE_ENTRIES {
        return Err(mlua::Error::runtime("Lua observer limit"));
    }
    observers.0.push((id, f.clone()));
    Ok(())
}

/// Collect writers before converting any field, including timer observers
/// created by the skin before the root table was available.
pub(in crate::lua) fn record_input_callbacks(
    lua: &Lua,
    value: &Value,
    probe: &Arc<Mutex<MainStateProbe>>,
) -> Result<()> {
    let Some(root) = value.as_table() else { return Ok(()) };
    let mut writes = CallbackWrites::default();
    let mut shared_flags = false;
    let mut remaining = LUA_MAX_TABLE_ENTRIES;
    let observers = lua.remove_app_data::<ProvisionalObservers>().unwrap_or_default().0;
    let mut queue: Vec<_> = observers.iter().map(|(_, f)| f.clone()).collect();
    let flags =
        probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?.runtime_flags.clone();
    for (group, fields) in [
        ("image", &["act"][..]),
        ("imageset", &["act", "value"]),
        ("destination", &["act", "draw", "timer"]),
        ("slider", &["event", "value"]),
        ("customTimers", &["timer"]),
        ("customEvents", &["action", "condition"]),
        ("value", &["value"]),
        ("graph", &["value"]),
        ("text", &["value"]),
    ] {
        let Ok(entries) = root.raw_get::<Table>(group) else { continue };
        for entry in entries.pairs::<Value, Value>() {
            remaining = remaining.checked_sub(1).ok_or_else(|| anyhow!("Lua input table limit"))?;
            let (_, Value::Table(entry)) = entry? else { continue };
            for &field in fields {
                match entry.raw_get::<Value>(field)? {
                    Value::Function(f) => {
                        if !flags.is_empty()
                            && CallbackShape::inspect(lua, &f).is_some_and(|s| {
                                (flags.iter().any(|flag| s.uses(&flag.field))
                                    || matches!(field, "act" | "action" | "event" | "timer")
                                        && (s.uses("CUSTOMS") || !s.captures.is_empty()))
                                    && !(field == "act" && s.simple_toggle(lua))
                                    && !(field == "action" && s.can_capture_audio(lua))
                            })
                        {
                            shared_flags = true;
                        }
                        queue.push(f);
                    }
                    Value::String(_) if matches!(field, "act" | "event" | "action") => {
                        shared_flags = true
                    }
                    _ => {}
                }
            }
        }
    }
    // Scan each Lua closure once. Link callers to writers and readers of
    // the same upvalue cell even if Lua uses different local variable names.
    let mut shapes = BTreeMap::new();
    let mut callers = BTreeMap::<usize, Vec<usize>>::new();
    while let Some(f) = queue.pop() {
        let id = f.to_pointer() as usize;
        if shapes.contains_key(&id) || f.info().what != "Lua" {
            continue;
        }
        remaining = remaining.checked_sub(1).ok_or_else(|| anyhow!("Lua callback limit"))?;
        let Some(mut shape) = CallbackShape::inspect(lua, &f) else { continue };
        if shape.captures("result_mode")
            && let Some((_, mode)) = lua_result_mode_upvalue(lua, &f)
            && matches!(root.raw_get::<i32>("type"), Ok(7 | 15))
        {
            record_local_result_panel_default(probe, mode);
        }
        writes.record(&shape);
        if shape.calls_function() || shape.nested_effects {
            for helper in shape.helpers() {
                callers.entry(helper.to_pointer() as usize).or_default().push(id);
                queue.push(helper);
            }
        }
        // Only helper discovery needs these mlua handles. Release their
        // reference-stack slots before scanning the next closure.
        shape.refs.functions = Vec::new();
        shapes.insert(id, shape);
    }
    // A helper may only see the table as a parameter. Track the tables
    // supplied by its callers, including forwarding wrappers.
    let mut indirect = shapes
        .iter()
        .filter_map(|(&id, s)| (s.writes_state() && s.refs.indirect_write).then_some(id))
        .collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    while let Some(id) = indirect.pop() {
        for &caller in callers.get(&id).into_iter().flatten() {
            if visited.insert(caller) {
                let shape = &shapes[&caller];
                writes.tables.extend(&shape.refs.passed);
                if shape.args {
                    indirect.push(caller);
                }
            }
        }
    }
    let mut pending: Vec<_> = shapes.iter().filter_map(|(&id, s)| s.panel.then_some(id)).collect();
    while let Some(id) = pending.pop() {
        if writes.panel.insert(id) {
            pending.extend(callers.get(&id).into_iter().flatten().copied());
        }
    }
    for (id, shape) in shapes {
        if callers.contains_key(&id)
            && flags.iter().any(|flag| shape.uses(&flag.field))
            && !shape.toggle_body(lua)
        {
            shared_flags = true;
        }
        let shared = writes.reads_shared(&shape);
        if shared || shape.writes_state() || shape.nested_effects {
            // A private clock may be recognized in its own callback, never
            // through another function which also does unrelated work.
            if shared {
                writes.dependent.insert(id);
            }
            pending.push(id);
        }
    }
    while let Some(id) = pending.pop() {
        for caller in callers.remove(&id).unwrap_or_default() {
            if writes.dependent.insert(caller) {
                pending.push(caller);
            }
        }
    }
    let invalid = observers
        .iter()
        .filter_map(|(timer, f)| {
            let id = f.to_pointer() as usize;
            (writes.dependent.contains(&id) || writes.panel.contains(&id)).then_some(*timer)
        })
        .collect::<BTreeSet<_>>();
    lua.set_app_data(writes);
    let mut probe = probe.lock().map_err(|_| anyhow!("main_state probe lock poisoned"))?;
    probe.unsupported_dynamic_timers.extend(invalid);
    probe.unsupported_dynamic_timers.sort_unstable();
    probe.unsupported_dynamic_timers.dedup();
    // A runtime toggle and a compiled observer would use separate flags.
    if !probe.runtime_flags.is_empty()
        && (shared_flags || !probe.unsupported_dynamic_timers.is_empty())
    {
        let timers = probe
            .dynamic_timers
            .iter()
            .filter_map(|(id, expr)| expr.contains("runtime_flag(").then_some(*id))
            .collect::<Vec<_>>();
        probe.unsupported_dynamic_timers.extend(timers);
        probe.runtime_flags.clear();
    }
    Ok(())
}
