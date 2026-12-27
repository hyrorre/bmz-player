//! beatoraja JSON skin のロード/前処理 (include 展開、trailing comma 除去、
//! 整数キー正規化、property 既定オプション算出)。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use bmz_skin_assets::SkinPathContext;
use serde_json::{Map as JsonMap, Value as JsonValue};

pub fn load_json_value(path: &Path) -> Result<JsonValue> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read skin json: {}", path.display()))?;
    parse_json_skin_text(&decode_json_skin_bytes(&bytes))
        .with_context(|| format!("failed to parse skin json: {}", path.display()))
}

/// Parses beatoraja JSON skin text after the lenient preprocessing that libGDX's
/// `JsonReader` accepts: comments, missing commas between values, and trailing commas.
pub fn parse_json_skin_text(text: &str) -> Result<JsonValue> {
    let text = strip_json_comments(text)?;
    let text = strip_json_trailing_commas(&text);
    let text = insert_missing_commas_between_json_values(&text);
    Ok(serde_json::from_str(&text)?)
}

/// Decodes skin JSON bytes as UTF-8 (with an optional BOM), falling back to
/// Shift_JIS (CP932). beatoraja reads JSON skins with `FileReader`, whose
/// platform-default charset is MS932 on Japanese Windows, so CP932 skins exist.
pub fn decode_json_skin_bytes(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text),
        Err(_) => encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0,
    }
}

/// Removes `// ...` line comments and `/* ... */` block comments outside strings.
///
/// A line comment keeps its terminating newline, and a block comment becomes a
/// space plus the newlines it contained, so token boundaries and line numbers in
/// later parse errors stay intact. An unterminated block comment is an error.
pub fn strip_json_comments(input: &str) -> Result<String> {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            output.push(ch);
            continue;
        }
        if ch != '/' {
            output.push(ch);
            continue;
        }
        match chars.peek() {
            Some('/') => {
                while let Some(next) = chars.peek() {
                    if matches!(next, '\n' | '\r') {
                        break;
                    }
                    chars.next();
                }
            }
            Some('*') => {
                chars.next();
                output.push(' ');
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        closed = true;
                        break;
                    }
                    if matches!(next, '\n' | '\r') {
                        output.push(next);
                    }
                }
                anyhow::ensure!(closed, "unterminated block comment in skin json");
            }
            _ => output.push(ch),
        }
    }

    Ok(output)
}

pub fn strip_json_trailing_commas(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            output.push(ch);
            continue;
        }

        if ch == ',' {
            let mut lookahead = chars.clone();
            while matches!(lookahead.peek(), Some(next) if next.is_whitespace()) {
                lookahead.next();
            }
            if matches!(lookahead.peek(), Some(']' | '}')) {
                continue;
            }
        }

        output.push(ch);
    }

    output
}

pub fn insert_missing_commas_between_json_values(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        output.push(ch);
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            continue;
        }
        if ch != '}' && ch != ']' {
            continue;
        }

        let mut lookahead = chars.clone();
        let mut whitespace = String::new();
        while let Some(next) = lookahead.peek().copied() {
            if next.is_whitespace() {
                whitespace.push(next);
                lookahead.next();
            } else {
                break;
            }
        }
        if matches!(lookahead.peek(), Some('{') | Some('[')) {
            output.push(',');
        }
    }

    output
}

pub fn normalize_json_skin_integer_numbers(value: JsonValue) -> JsonValue {
    normalize_json_skin_integer_numbers_for_key(None, value)
}

pub fn normalize_json_skin_integer_numbers_for_key(
    key: Option<&str>,
    value: JsonValue,
) -> JsonValue {
    match value {
        JsonValue::Array(values) => JsonValue::Array(
            values
                .into_iter()
                .map(|value| {
                    if is_json_skin_integer_key(key) {
                        normalize_json_skin_integer_value(value)
                    } else {
                        normalize_json_skin_integer_numbers_for_key(key, value)
                    }
                })
                .collect(),
        ),
        JsonValue::Object(map) => JsonValue::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let value = if is_json_skin_integer_key(Some(&key)) {
                        normalize_json_skin_integer_value(value)
                    } else {
                        normalize_json_skin_integer_numbers_for_key(Some(&key), value)
                    };
                    (key, value)
                })
                .collect::<JsonMap<_, _>>(),
        ),
        JsonValue::Number(number) if is_json_skin_integer_key(key) => {
            json_number_to_rounded_i64(&number)
                .and_then(serde_json::Number::from_i128)
                .map(JsonValue::Number)
                .unwrap_or(JsonValue::Number(number))
        }
        value => value,
    }
}

pub fn normalize_json_skin_integer_value(value: JsonValue) -> JsonValue {
    match value {
        JsonValue::Number(number) => json_number_to_rounded_i64(&number)
            .and_then(serde_json::Number::from_i128)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Number(number)),
        JsonValue::Array(values) => {
            JsonValue::Array(values.into_iter().map(normalize_json_skin_integer_value).collect())
        }
        JsonValue::Object(map) => JsonValue::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let value = if is_json_skin_integer_key(Some(&key)) {
                        normalize_json_skin_integer_value(value)
                    } else {
                        normalize_json_skin_integer_numbers_for_key(Some(&key), value)
                    };
                    (key, value)
                })
                .collect::<JsonMap<_, _>>(),
        ),
        value => value,
    }
}

/// Lua table / LR2 csv から生成した JSON 値向けの整数キー正規化。
///
/// `normalize_json_skin_integer_numbers` (JSON skin ファイル向け) との違いは、
/// Lua 変換が `x = {10}` のような長さ 1 の配列を作ることがあるため、
/// スカラー期待の整数キー (`op` / `offsets` / `time` 以外) では配列を
/// アンラップしてスカラーへ畳み込む点。`offset` は定義の配列にも使うため、
/// オブジェクトや配列を含む場合は1件でも配列を維持する。
pub fn normalize_lua_json_skin_integer_numbers(mut value: JsonValue) -> JsonValue {
    // In place: rebuilding every map of a large document costs more than the rounding.
    normalize_lua_json_skin_integer_numbers_for_key(None, &mut value);
    value
}

fn normalize_lua_json_skin_integer_numbers_for_key(key: Option<&str>, value: &mut JsonValue) {
    match value {
        JsonValue::Array(values)
            if is_json_skin_scalar_integer_key(key)
                && values.len() == 1
                && !matches!(values[0], JsonValue::Object(_) | JsonValue::Array(_)) =>
        {
            let mut scalar = values.remove(0);
            normalize_lua_json_skin_integer_value(&mut scalar);
            *value = scalar;
        }
        JsonValue::Array(values) => {
            let integer_key = is_json_skin_integer_key(key);
            for value in values {
                if integer_key {
                    normalize_lua_json_skin_integer_value(value);
                } else {
                    normalize_lua_json_skin_integer_numbers_for_key(key, value);
                }
            }
        }
        JsonValue::Object(map) => {
            for (key, value) in map.iter_mut() {
                normalize_lua_json_skin_integer_numbers_for_key(Some(key), value);
            }
        }
        JsonValue::Number(number) if is_json_skin_integer_key(key) => round_json_integer(number),
        _ => {}
    }
}

fn is_json_skin_scalar_integer_key(key: Option<&str>) -> bool {
    is_json_skin_integer_key(key) && !matches!(key, Some("op" | "offsets" | "time"))
}

fn normalize_lua_json_skin_integer_value(value: &mut JsonValue) {
    match value {
        JsonValue::Number(number) => round_json_integer(number),
        JsonValue::Array(values) => {
            values.iter_mut().for_each(normalize_lua_json_skin_integer_value)
        }
        JsonValue::Object(map) => {
            for (key, value) in map.iter_mut() {
                normalize_lua_json_skin_integer_numbers_for_key(Some(key), value);
            }
        }
        _ => {}
    }
}

fn round_json_integer(number: &mut serde_json::Number) {
    if let Some(rounded) =
        json_number_to_rounded_i64(number).and_then(serde_json::Number::from_i128)
    {
        *number = rounded;
    }
}

pub fn json_number_to_rounded_i64(number: &serde_json::Number) -> Option<i128> {
    if let Some(value) = number.as_i64() {
        return Some(value as i128);
    }
    if let Some(value) = number.as_u64() {
        return Some(value as i128);
    }
    let value = number.as_f64()?;
    if !value.is_finite() || value < i64::MIN as f64 || value > i64::MAX as f64 {
        return None;
    }
    Some(value.round() as i128)
}

pub fn is_json_skin_integer_key(key: Option<&str>) -> bool {
    matches!(
        key,
        Some(
            "a" | "acc"
                | "align"
                | "angle"
                | "b"
                | "blend"
                | "center"
                | "click"
                | "clip_x"
                | "clip_y"
                | "clip_w"
                | "clip_h"
                | "cycle"
                | "decimals"
                | "decimal"
                | "digit"
                | "disapearLine"
                | "divx"
                | "divy"
                | "endtime"
                | "filter"
                | "g"
                | "h"
                | "index"
                | "len"
                | "loop"
                | "max"
                | "min"
                | "minus"
                | "offset"
                | "offsets"
                | "op"
                | "padding"
                | "parts"
                | "plus"
                | "percent"
                | "r"
                | "range"
                | "ref"
                | "size"
                | "space"
                | "starttime"
                | "stretch"
                | "time"
                | "timer"
                | "type"
                | "w"
                | "x"
                | "y"
                | "zeropadding"
        )
    )
}

pub fn expand_json_skin_value(
    value: JsonValue,
    current_dir: &Path,
    root_dir: &Path,
    enabled_options: &[i32],
) -> Result<JsonValue> {
    let context = SkinPathContext::for_directory(root_dir)?;
    expand_json_skin_value_with_context(value, current_dir, &context, enabled_options)
}

pub fn expand_json_skin_value_with_context(
    value: JsonValue,
    current_dir: &Path,
    context: &SkinPathContext,
    enabled_options: &[i32],
) -> Result<JsonValue> {
    let mut budget = ExpansionBudget { files: 1, nodes: 0 };
    let expanded = expand_json_skin_value_inner(
        value,
        current_dir,
        context,
        enabled_options,
        &mut Vec::new(),
        &mut budget,
        0,
    )?;
    budget.add_node()?;
    Ok(expanded)
}

const MAX_EXPANSION_FILES: usize = 4096;
const MAX_EXPANSION_NODES: usize = 1_000_000;
const MAX_EXPANSION_DEPTH: usize = 64;

struct ExpansionBudget {
    files: usize,
    nodes: usize,
}

impl ExpansionBudget {
    // Literal label maps still count towards the same limits as expanded values.
    fn count_literal(&mut self, value: &JsonValue, depth: usize) -> Result<()> {
        check_expansion_depth(depth)?;
        self.add_node()?;
        match value {
            JsonValue::Object(map) => {
                for child in map.values() {
                    self.count_literal(child, depth + 1)?;
                }
            }
            JsonValue::Array(items) => {
                for child in items {
                    self.count_literal(child, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn add_node(&mut self) -> Result<()> {
        anyhow::ensure!(
            self.nodes < MAX_EXPANSION_NODES,
            "skin json expansion exceeds maximum nodes ({MAX_EXPANSION_NODES})"
        );
        self.nodes += 1;
        Ok(())
    }

    fn append_included(&mut self, output: &mut Vec<JsonValue>, value: JsonValue) -> Result<()> {
        match value {
            // Children are already counted. The flattened array itself is not retained.
            JsonValue::Array(values) => output.extend(values),
            other => {
                self.add_node()?;
                output.push(other);
            }
        }
        Ok(())
    }
}

fn resolve_include(
    include: &JsonValue,
    current_dir: &Path,
    context: &SkinPathContext,
    active: &[PathBuf],
    budget: &mut ExpansionBudget,
) -> Result<PathBuf> {
    let path = load_included_json_with_context(include, current_dir, context)?;
    anyhow::ensure!(!active.contains(&path), "cyclic skin json include: {}", path.display());
    anyhow::ensure!(
        budget.files < MAX_EXPANSION_FILES,
        "skin json expansion exceeds maximum files ({MAX_EXPANSION_FILES})"
    );
    budget.files += 1;
    Ok(path)
}

fn expand_include(
    include: &JsonValue,
    current_dir: &Path,
    context: &SkinPathContext,
    enabled_options: &[i32],
    active: &mut Vec<PathBuf>,
    budget: &mut ExpansionBudget,
    depth: usize,
) -> Result<JsonValue> {
    let path = resolve_include(include, current_dir, context, active, budget)?;
    active.push(path.clone());
    let result = expand_json_skin_value_inner(
        load_json_value(&path)?,
        path.parent().unwrap_or(current_dir),
        context,
        enabled_options,
        active,
        budget,
        depth + 1,
    );
    active.pop();
    result
}

fn check_expansion_depth(depth: usize) -> Result<()> {
    anyhow::ensure!(
        depth < MAX_EXPANSION_DEPTH,
        "skin json expansion exceeds maximum depth ({MAX_EXPANSION_DEPTH})"
    );
    Ok(())
}

fn expand_json_skin_value_inner(
    value: JsonValue,
    current_dir: &Path,
    context: &SkinPathContext,
    enabled_options: &[i32],
    active: &mut Vec<PathBuf>,
    budget: &mut ExpansionBudget,
    depth: usize,
) -> Result<JsonValue> {
    // Count each value's root when attaching it to its parent. This lets array
    // includes flatten without charging a node for the discarded array wrapper.
    check_expansion_depth(depth)?;
    match value {
        JsonValue::Array(items) => {
            let mut expanded = Vec::new();
            for item in items {
                // JsonSkinSerializer treats a nested list of clauses as one object.
                // Flat conditional array items below can contribute multiple values.
                let item = match item {
                    JsonValue::Array(branches)
                        if !branches.is_empty()
                            && branches.iter().all(|branch| {
                                branch.get("if").is_some() && branch.get("value").is_some()
                            }) =>
                    {
                        let Some(mut branch) = branches
                            .into_iter()
                            .find(|branch| test_json_option(branch.get("if"), enabled_options))
                        else {
                            continue;
                        };
                        branch["value"].take()
                    }
                    item => item,
                };
                if let JsonValue::Object(object) = &item {
                    if let Some(include) = object.get("include") {
                        let included_value = expand_include(
                            include,
                            current_dir,
                            context,
                            enabled_options,
                            active,
                            budget,
                            depth,
                        )?;
                        budget.append_included(&mut expanded, included_value)?;
                        continue;
                    }
                    if object.contains_key("if")
                        && (object.contains_key("value") || object.contains_key("values"))
                    {
                        if test_json_option(object.get("if"), enabled_options) {
                            if let Some(value) = object.get("value") {
                                let value = expand_json_skin_value_inner(
                                    value.clone(),
                                    current_dir,
                                    context,
                                    enabled_options,
                                    active,
                                    budget,
                                    depth + 1,
                                )?;
                                budget.add_node()?;
                                expanded.push(value);
                            }
                            if let Some(values) = object.get("values") {
                                let values = expand_json_skin_value_inner(
                                    values.clone(),
                                    current_dir,
                                    context,
                                    enabled_options,
                                    active,
                                    budget,
                                    depth + 1,
                                )?;
                                budget.append_included(&mut expanded, values)?;
                            }
                        }
                        continue;
                    }
                }
                let value = expand_json_skin_value_inner(
                    item,
                    current_dir,
                    context,
                    enabled_options,
                    active,
                    budget,
                    depth + 1,
                )?;
                budget.add_node()?;
                expanded.push(value);
            }
            Ok(JsonValue::Array(expanded))
        }
        JsonValue::Object(mut object) => {
            if let Some(include) = object.get("include") {
                return expand_include(
                    include,
                    current_dir,
                    context,
                    enabled_options,
                    active,
                    budget,
                    depth,
                );
            }
            if object.contains_key("if") && object.contains_key("value") {
                return if test_json_option(object.get("if"), enabled_options) {
                    expand_json_skin_value_inner(
                        object.remove("value").unwrap_or(JsonValue::Null),
                        current_dir,
                        context,
                        enabled_options,
                        active,
                        budget,
                        depth + 1,
                    )
                } else {
                    Ok(JsonValue::Null)
                };
            }
            let mut expanded = JsonMap::new();
            for (key, value) in object {
                if crate::SKIN_LABEL_FIELDS.contains(&key.as_str()) {
                    // Only the whole dictionary can be external. An item named
                    // "include" has an object value and remains a literal key.
                    let (value, label_depth) = if let Some(map) = value.as_object()
                        && map.len() == 1
                        && let Some(include) = map.get("include").filter(|v| v.is_string())
                    {
                        check_expansion_depth(depth + 2)?;
                        let path = resolve_include(include, current_dir, context, active, budget)?;
                        (load_json_value(&path)?, depth + 2)
                    } else {
                        (value, depth + 1)
                    };
                    budget.count_literal(&value, label_depth)?;
                    expanded.insert(key, value);
                    continue;
                }
                let value = expand_json_skin_value_inner(
                    value,
                    current_dir,
                    context,
                    enabled_options,
                    active,
                    budget,
                    depth + 1,
                )?;
                budget.add_node()?;
                expanded.insert(key, value);
            }
            Ok(JsonValue::Object(expanded))
        }
        other => Ok(other),
    }
}

pub fn load_included_json(
    include: &JsonValue,
    current_dir: &Path,
    root_dir: &Path,
) -> Result<PathBuf> {
    load_included_json_with_context(
        include,
        current_dir,
        &SkinPathContext::for_directory(root_dir)?,
    )
}

fn load_included_json_with_context(
    include: &JsonValue,
    current_dir: &Path,
    context: &SkinPathContext,
) -> Result<PathBuf> {
    let include =
        include.as_str().ok_or_else(|| anyhow::anyhow!("skin json include must be a string"))?;
    context.with_base_directory(current_dir)?.resolve_file(include)
}

pub fn test_json_option(option: Option<&JsonValue>, enabled_options: &[i32]) -> bool {
    let Some(option) = option else {
        return true;
    };
    match option {
        JsonValue::Number(number) => number.as_i64().is_some_and(|value| {
            test_json_option_number(i32::try_from(value).unwrap_or(i32::MIN), enabled_options)
        }),
        JsonValue::Array(values) => values.iter().all(|value| match value {
            JsonValue::Number(number) => number.as_i64().is_some_and(|value| {
                test_json_option_number(i32::try_from(value).unwrap_or(i32::MIN), enabled_options)
            }),
            JsonValue::Array(or_values) => or_values.iter().any(|or_value| {
                let JsonValue::Number(number) = or_value else {
                    return false;
                };
                number.as_i64().is_some_and(|value| {
                    test_json_option_number(
                        i32::try_from(value).unwrap_or(i32::MIN),
                        enabled_options,
                    )
                })
            }),
            _ => false,
        }),
        _ => false,
    }
}

pub fn test_json_option_number(option: i32, enabled_options: &[i32]) -> bool {
    if option >= 0 {
        enabled_options.contains(&option)
    } else {
        !enabled_options.contains(&-option)
    }
}

pub fn default_enabled_options(value: &JsonValue) -> Vec<i32> {
    let Some(properties) = value.get("property").and_then(JsonValue::as_array) else {
        return Vec::new();
    };
    properties.iter().filter_map(default_property_option).collect()
}

pub fn default_property_option(property: &JsonValue) -> Option<i32> {
    let items = property.get("item")?.as_array()?;
    let default_name = property.get("def").and_then(JsonValue::as_str).unwrap_or_default();
    if let Some(default_item) = items.iter().find(|item| {
        !default_name.is_empty()
            && item.get("name").and_then(JsonValue::as_str).is_some_and(|name| name == default_name)
    }) {
        return default_item
            .get("op")
            .and_then(JsonValue::as_i64)
            .and_then(|op| i32::try_from(op).ok());
    }
    items
        .first()
        .and_then(|item| item.get("op"))
        .and_then(JsonValue::as_i64)
        .and_then(|op| i32::try_from(op).ok())
}

#[cfg(test)]
mod include_tests {
    use super::*;

    #[test]
    fn label_keys_are_literal_even_in_an_included_skin() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("skin.json");
        std::fs::write(&path, r#"{"include":"header.json"}"#)?;
        let header = serde_json::json!({
            "type": 5,
            "propertyLabels": {"p": {"items": {"include": {"en": "Include"}}}},
            "filepathLabels": {"if": {"name": {"ja": "条件"}}, "value": {"name": {"ja": "値"}}},
            "offsetLabels": {"include": {"ja": "表示位置"}},
            "name": {"if": [], "value": "Test"}
        });
        std::fs::write(root.path().join("header.json"), header.to_string())?;
        let doc = crate::SkinDocument::load_typed_beatoraja_json(&path)?.unwrap();
        assert_eq!(doc.name, "Test");
        assert_eq!(doc.property_labels["p"].items["include"]["en"], "Include");
        assert_eq!(doc.filepath_labels["if"].name["ja"], "条件");
        assert_eq!(doc.filepath_labels["value"].name["ja"], "値");
        assert_eq!(doc.offset_labels["include"]["ja"], "表示位置");
        Ok(())
    }

    #[test]
    fn label_dictionaries_include_relative_to_the_declaring_header() -> Result<()> {
        let root = tempfile::tempdir()?;
        let parts = root.path().join("parts");
        std::fs::create_dir(&parts)?;
        let path = root.path().join("skin.json");
        std::fs::write(&path, r#"{"include":"parts/header.json"}"#)?;
        let header = serde_json::json!({
            "type": 5,
            "propertyLabels": {"include": "options.json"},
            "filepathLabels": {"include": "files.json"},
            "offsetLabels": {"include": "positions.json"}
        });
        std::fs::write(parts.join("header.json"), header.to_string())?;
        std::fs::write(parts.join("options.json"), r#"{"include":{"name":{"en":"Option"}}}"#)?;
        std::fs::write(
            parts.join("files.json"),
            r#"{"if":{"items":{"img/Blue.png":{"ja":"青"}}},"value":{"name":{"en":"Image"}}}"#,
        )?;
        std::fs::write(parts.join("positions.json"), r#"{"include":{"ja":"位置"}}"#)?;
        let doc = crate::SkinDocument::load_typed_beatoraja_json(&path)?.unwrap();
        assert_eq!(doc.property_labels["include"].name["en"], "Option");
        assert_eq!(doc.filepath_labels["if"].items["img/Blue.png"]["ja"], "青");
        assert_eq!(doc.filepath_labels["value"].name["en"], "Image");
        assert_eq!(doc.offset_labels["include"]["ja"], "位置");
        Ok(())
    }

    #[test]
    fn label_includes_do_not_expand_nested_or_mixed_directives() -> Result<()> {
        let root = tempfile::tempdir()?;
        let literal = serde_json::json!({"include": "missing.json"});
        std::fs::write(root.path().join("labels.json"), literal.to_string())?;
        let raw = serde_json::json!({
            "propertyLabels": {"include": "labels.json"},
            "filepathLabels": {"include": "missing.json", "other": {}},
            "offsetLabels": {"position": literal}
        });
        let expanded = expand_json_skin_value(raw.clone(), root.path(), root.path(), &[])?;
        assert_eq!(expanded["propertyLabels"], literal);
        assert_eq!(expanded["filepathLabels"], raw["filepathLabels"]);
        assert_eq!(expanded["offsetLabels"], raw["offsetLabels"]);
        Ok(())
    }

    #[test]
    fn label_includes_share_the_file_depth_and_node_limits() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("labels.json"), r#"{"include":{"ja":"位置"}}"#)?;
        let context = SkinPathContext::for_directory(root.path())?;
        let expand = |files, nodes, depth| {
            expand_json_skin_value_inner(
                serde_json::json!({"offsetLabels": {"include": "labels.json"}}),
                root.path(),
                &context,
                &[],
                &mut Vec::new(),
                &mut ExpansionBudget { files, nodes },
                depth,
            )
        };
        expand(MAX_EXPANSION_FILES - 1, MAX_EXPANSION_NODES - 3, MAX_EXPANSION_DEPTH - 5)?;
        assert!(expand(MAX_EXPANSION_FILES, 0, 0).unwrap_err().to_string().contains("files"));
        assert!(expand(1, MAX_EXPANSION_NODES - 2, 0).unwrap_err().to_string().contains("nodes"));
        assert!(expand(1, 0, MAX_EXPANSION_DEPTH - 4).unwrap_err().to_string().contains("depth"));
        Ok(())
    }

    #[test]
    fn literal_labels_share_the_expansion_limits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let context = SkinPathContext::for_directory(root.path())?;
        let expand = |nodes, depth| {
            expand_json_skin_value_inner(
                serde_json::json!({"offsetLabels": {"include": {"ja": "位置"}}}),
                root.path(),
                &context,
                &[],
                &mut Vec::new(),
                &mut ExpansionBudget { files: 1, nodes },
                depth,
            )
        };
        expand(MAX_EXPANSION_NODES - 3, MAX_EXPANSION_DEPTH - 4)?;
        assert!(expand(MAX_EXPANSION_NODES - 2, 0).unwrap_err().to_string().contains("nodes"));
        assert!(expand(0, MAX_EXPANSION_DEPTH - 3).unwrap_err().to_string().contains("depth"));
        Ok(())
    }

    #[test]
    fn resource_case_json_includes_use_each_files_directory() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("Parts"))?;
        std::fs::write(root.path().join("Parts/A.Json"), r#"{"include":"b.json"}"#)?;
        std::fs::write(root.path().join("Parts/B.JSON"), r#"{"id":"CaseSensitive"}"#)?;
        let value = expand_json_skin_value(
            serde_json::json!({"include":"parts/a.JSON"}),
            root.path(),
            root.path(),
            &[],
        )?;
        assert_eq!(value["id"], "CaseSensitive");
        Ok(())
    }

    #[test]
    fn nested_skin_conditions_pick_one_branch_and_flat_conditions_keep_all_matches() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = serde_json::json!({
            "text": [[
                {"if":[924], "value":{"id":"wide"}},
                {"if":[], "value":{"id":"default"}}
            ]],
            "destination": [{"id":"bga", "dst":[
                [{"if":[924], "value":{"x":1000}}, {"if":[], "value":{"x":700}}],
                [{"if":[950], "value":{"include":"unused.json"}}],
                {"if":[[920,924]], "value":{"time":1000}},
                {"if":[], "value":{"time":2000}}
            ]}]
        });
        for (op, id, x) in [(924, "wide", 1000), (920, "default", 700)] {
            let expanded = expand_json_skin_value(raw.clone(), dir.path(), dir.path(), &[op])?;
            assert_eq!(expanded["text"], serde_json::json!([{"id":id}]));
            assert_eq!(
                expanded["destination"][0]["dst"],
                serde_json::json!([{"x":x},{"time":1000},{"time":2000}])
            );
        }
        Ok(())
    }

    #[test]
    fn exponentially_reused_includes_exhaust_the_shared_file_budget() -> Result<()> {
        let root = tempfile::tempdir()?;
        for index in 0..30 {
            let child = format!("{}.json", index + 1);
            std::fs::write(
                root.path().join(format!("{index}.json")),
                serde_json::json!([{"include": child}, {"include": child}]).to_string(),
            )?;
        }
        std::fs::write(root.path().join("30.json"), "[0]")?;
        let error = expand_json_skin_value(
            serde_json::json!({"include": "0.json"}),
            root.path(),
            root.path(),
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("maximum files (4096)"), "{error:#}");
        Ok(())
    }

    #[test]
    fn duplicate_includes_count_against_the_file_limit() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("empty.json"), "[]")?;
        let mut includes =
            vec![serde_json::json!({"include": "empty.json"}); MAX_EXPANSION_FILES - 1];
        assert_eq!(
            expand_json_skin_value(
                JsonValue::Array(includes.clone()),
                root.path(),
                root.path(),
                &[],
            )?,
            serde_json::json!([])
        );
        includes.push(serde_json::json!({"include": "empty.json"}));
        assert!(
            expand_json_skin_value(JsonValue::Array(includes), root.path(), root.path(), &[])
                .unwrap_err()
                .to_string()
                .contains("maximum files")
        );
        Ok(())
    }

    #[test]
    fn expanded_node_budget_counts_retained_arrays_objects_and_scalars() -> Result<()> {
        let root = tempfile::tempdir()?;
        // Each object, its array, and the scalar contribute three retained nodes.
        let count = (MAX_EXPANSION_NODES - 1) / 3;
        let item = serde_json::json!({"item": [0]});
        std::fs::write(root.path().join("values.json"), serde_json::to_vec(&vec![&item; count])?)?;
        let expanded = expand_json_skin_value(
            serde_json::json!([{"include": "values.json"}]),
            root.path(),
            root.path(),
            &[],
        )?;
        assert_eq!(expanded.as_array().unwrap().len(), count);
        drop(expanded);
        assert!(
            expand_json_skin_value(
                serde_json::json!([{"include": "values.json"}, null]),
                root.path(),
                root.path(),
                &[],
            )
            .unwrap_err()
            .to_string()
            .contains("maximum nodes (1000000)")
        );
        Ok(())
    }

    #[test]
    fn includes_reject_cycles_and_depth_but_allow_reuse() {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root =
            std::env::temp_dir().join(format!("bmz-json-include-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let expand = |value| expand_json_skin_value(value, &root, &root, &[]);
        std::fs::write(root.join("a.json"), r#"{"include":"./b.json"}"#).unwrap();
        std::fs::write(root.join("b.json"), r#"[{"include":"a.json"}]"#).unwrap();
        assert!(
            expand(serde_json::json!({"include":"a.json"}))
                .unwrap_err()
                .to_string()
                .contains("cyclic")
        );
        std::fs::write(root.join("b.json"), "[1,2]").unwrap();
        assert_eq!(
            expand(serde_json::json!([{"include":"a.json"},{"include":"a.json"}])).unwrap(),
            serde_json::json!([1, 2, 1, 2])
        );
        for i in 0..65 {
            std::fs::write(
                root.join(format!("depth{i}.json")),
                format!(r#"{{"include":"depth{}.json"}}"#, i + 1),
            )
            .unwrap();
        }
        assert!(
            expand(serde_json::json!({"include":"depth0.json"}))
                .unwrap_err()
                .to_string()
                .contains("maximum depth")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
