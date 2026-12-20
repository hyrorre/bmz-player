use mlua::{ChunkMode, Error, Function, Lua, Value};

/// `bmz.option` is a plain table. Proxying it would change rawget and iteration.
/// Mark VMs that can reach it, including through the global environment.
pub(super) struct RawOptionAccess;

pub(super) fn compile_skin_source(lua: &Lua, source: &str, name: &str) -> mlua::Result<Function> {
    // Match whole identifiers so common names such as OP_GRAPH do not count as _G.
    if lua.app_data_ref::<RawOptionAccess>().is_none()
        && source
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|word| matches!(word, "bmz" | "_G" | "_ENV" | "package"))
    {
        lua.set_app_data(RawOptionAccess);
    }
    let compile =
        |source: &str| lua.load(source).set_name(name).set_mode(ChunkMode::Text).into_function();
    match compile(source) {
        Err(error)
            if matches!(&error, Error::SyntaxError { message, .. }
                if message.contains(": invalid escape sequence near ")) =>
        {
            match normalize_luaj_escapes(source) {
                Some(normalized) => compile(&normalized),
                None => Err(error),
            }
        }
        result => result,
    }
}

pub(super) fn eval_skin_source(lua: &Lua, source: &str, name: &str) -> mlua::Result<Value> {
    // Keep the expression-then-statement behavior of mlua's Chunk::eval.
    if !source.starts_with('\x1b')
        && let Ok(function) = compile_skin_source(lua, &format!("return {source}"), name)
    {
        return function.call(());
    }
    compile_skin_source(lua, source, name)?.call(())
}

/// LuaJ keeps the character following an unknown backslash in a short string.
/// Scan only after a compiler error, then submit the result to Lua 5.4 again.
fn normalize_luaj_escapes(source: &str) -> Option<String> {
    let bytes = source.as_bytes();
    let mut normalized = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"--") {
            i += 2;
            i = skip_long_bracket(bytes, i).unwrap_or_else(|| {
                bytes[i..]
                    .iter()
                    .position(|b| matches!(b, b'\r' | b'\n'))
                    .map_or(bytes.len(), |offset| i + offset)
            });
        } else if let Some(end) = skip_long_bracket(bytes, i) {
            i = end;
        } else if matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            while bytes.get(i) != Some(&quote) {
                match *bytes.get(i)? {
                    b'\r' | b'\n' => return None,
                    b'\\' => {
                        let slash = i;
                        i += 1;
                        let escaped = *bytes.get(i)?;
                        match escaped {
                            b'a'
                            | b'b'
                            | b'f'
                            | b'n'
                            | b'r'
                            | b't'
                            | b'v'
                            | b'\\'
                            | b'\''
                            | b'"'
                            | b'0'..=b'9' => {}
                            b'x' => {
                                if !bytes.get(i + 1..i + 3)?.iter().all(u8::is_ascii_hexdigit) {
                                    return None;
                                }
                                i += 2;
                            }
                            b'u' => {
                                if bytes.get(i + 1) != Some(&b'{') {
                                    return None;
                                }
                                let start = i + 2;
                                i = start;
                                while bytes.get(i).is_some_and(u8::is_ascii_hexdigit) {
                                    i += 1;
                                }
                                if i == start || bytes.get(i) != Some(&b'}') {
                                    return None;
                                }
                            }
                            b'z' => {
                                while bytes
                                    .get(i + 1)
                                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'\x0b')
                                {
                                    i += 1;
                                }
                            }
                            b'\r' | b'\n' => {
                                let paired = if escaped == b'\r' { b'\n' } else { b'\r' };
                                if bytes.get(i + 1) == Some(&paired) {
                                    i += 1;
                                }
                            }
                            _ => {
                                normalized.push_str(&source[copied..slash]);
                                copied = slash + 1;
                            }
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    if copied == 0 {
        return None;
    }
    normalized.push_str(&source[copied..]);
    Some(normalized)
}

fn skip_long_bracket(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut cursor = start + 1;
    while bytes.get(cursor) == Some(&b'=') {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'[') {
        return None;
    }
    let equals = cursor - start - 1;
    cursor += 1;
    while cursor < bytes.len() {
        if bytes[cursor] != b']' {
            cursor += 1;
            continue;
        }
        cursor += 1;
        let closing = cursor;
        while bytes.get(cursor) == Some(&b'=') {
            cursor += 1;
        }
        if cursor - closing == equals && bytes.get(cursor) == Some(&b']') {
            return Some(cursor + 1);
        }
    }
    Some(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_option_access_matches_whole_lua_identifiers() {
        for name in ["bmz", "_G", "_ENV", "package"] {
            let lua = Lua::new();
            eval_skin_source(&lua, "local OP_GRAPH = 'bmz_select_mode'", "skin").unwrap();
            assert!(lua.app_data_ref::<RawOptionAccess>().is_none());
            eval_skin_source(&lua, &format!("return ({name})"), "skin").unwrap();
            assert!(lua.app_data_ref::<RawOptionAccess>().is_some(), "{name}");
        }
    }

    #[test]
    fn retries_unknown_escapes_in_short_strings_only() {
        let lua = Lua::new();
        let source = r#"
            -- "not a string\q"
            --[==["neither is this\q"]==]
            return '\(lua\)\?\q\日' .. "\S\n\x41\065\u{3042}\\q\"\'"
                .. [==[long \q "quoted"]==] .. "a\z
                     b" .. "c\
d"
        "#;
        let normalized = normalize_luaj_escapes(source).unwrap();
        assert!(normalized.contains(r#"-- "not a string\q""#));
        assert!(normalized.contains(r#"--[==["neither is this\q"]==]"#));
        let value = compile_skin_source(&lua, source, "skin").unwrap().call::<String>(()).unwrap();
        assert_eq!(value, "(lua)?q日S\nAAあ\\q\"'long \\q \"quoted\"abc\nd");
        let value = eval_skin_source(&lua, r#"'\?'"#, "skin").unwrap();
        assert_eq!(value.as_string().unwrap().to_str().unwrap(), "?");
    }

    #[test]
    fn leaves_malformed_standard_escapes_as_errors() {
        let lua = Lua::new();
        for source in [
            r#"return "\xG1""#,
            r#"return "\q\x\A\B""#,
            r#"return "\q\u{1\A}""#,
            r#"return "\q\999""#,
            r#"return "\q" end"#,
        ] {
            assert!(compile_skin_source(&lua, source, "skin").is_err(), "{source}");
        }
    }
}
