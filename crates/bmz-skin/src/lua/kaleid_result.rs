use super::*;

pub(super) struct Layout {
    rows: usize,
    top_aligned: bool,
}

pub(super) fn layout(
    header: &JsonValue,
    options: &BTreeMap<String, i64>,
    state: &LuaLoadRuntimeState,
) -> Option<Layout> {
    let mode = *options.get("Dead Point")?;
    if header.get("name")? != "Kaleid / Result"
        || header.get("author")? != "KaleidBeat"
        || !matches!(mode, 910..=912)
        || !matches!(state.event_index_values.get(&40), Some(0..=5))
        || state.option_values.get(&2315) != Some(&true)
    {
        return None;
    }
    Some(Layout {
        rows: (2310..=2315).filter(|id| state.option_values.get(id) == Some(&true)).count(),
        top_aligned: mode == 911,
    })
}

// Kaleid builds a background, rule and three headings, then six destinations
// per row (marker, label, notes, measure, slash, last measure). Only the
// headings and HAZARD row change for bottom anchoring; top anchoring moves
// the remaining rows instead. Reuse the original IDs and callback handles.
pub(super) fn add_compact_layout(root: &mut JsonValue, layout: Layout) -> Option<()> {
    const HEADER: usize = 5;
    const ROW: usize = 6;
    const HEIGHT: i64 = 20;
    let notes = root.get("value")?.as_array()?.iter().find(|v| v["ref"] == 2315)?["id"]
        .as_str()?
        .to_owned();
    let destinations = root.get_mut("destination")?.as_array_mut()?;
    let start = destinations.iter().position(|d| d["id"] == notes)?.checked_sub(HEADER + 2)?;
    let end = start + HEADER + layout.rows * ROW;
    let full = destinations.get_mut(start..end)?;
    if full[0]["id"] != "blank"
        || full[0]["dst"][0]["h"] != 26 + HEIGHT * layout.rows as i64
        || full[1]["id"] != "blank"
        || full[HEADER..].as_chunks::<ROW>().0.iter().any(|row| row[0]["id"] != "blank")
        || full.iter().any(|d| d.get("op_expr").is_some())
    {
        return None;
    }
    let mut compact = Vec::new();
    let mut gated = Vec::new();
    for (index, dest) in full.iter().enumerate() {
        let hazard = (HEADER..HEADER + ROW).contains(&index);
        let shift = if layout.top_aligned {
            if index == 0 || index >= HEADER + ROW { HEIGHT } else { 0 }
        } else if (1..HEADER).contains(&index) {
            -HEIGHT
        } else {
            0
        };
        if layout.rows > 1 && !hazard {
            if index != 0 && shift == 0 {
                continue;
            }
            let mut copy = dest.clone();
            let frame = copy.get_mut("dst")?.get_mut(0)?;
            if index == 0 {
                frame["h"] = (frame["h"].as_i64()? - HEIGHT).into();
            }
            frame["y"] = (frame["y"].as_f64()? + shift as f64).into();
            copy["op_expr"] = serde_json::json!(["event_index(40) != 5"]);
            compact.push(copy);
        }
        gated.push(index);
    }
    for index in gated {
        full[index]["op_expr"] = serde_json::json!(["event_index(40) == 5"]);
    }
    destinations.splice(start..start, compact);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hazard_layout_requires_a_recorded_death_and_an_enabled_single_result_table() {
        let header = json!({"name":"Kaleid / Result", "author":"KaleidBeat"});
        let mut state = LuaLoadRuntimeState::default();
        let mut options = BTreeMap::from([("Dead Point".to_string(), 910)]);
        state.event_index_values.insert(40, 3);
        assert!(layout(&header, &options, &state).is_none());
        state.option_values.insert(2315, true);
        assert_eq!(layout(&header, &options, &state).unwrap().rows, 1);
        assert!(
            layout(&json!({"name":"Other", "author":"KaleidBeat"}), &options, &state).is_none()
        );
        state.event_index_values.insert(40, 6);
        assert!(layout(&header, &options, &state).is_none());
        state.event_index_values.insert(40, 5);
        options.insert("Dead Point".to_string(), 913);
        assert!(layout(&header, &options, &state).is_none());
    }

    #[test]
    fn compact_table_reuses_row_callbacks_and_excludes_hazard() {
        for top_aligned in [true, false] {
            let mut entries = vec![json!({"id":"blank","dst":[{"y":100}]}); 17];
            entries[0]["dst"][0]["h"] = json!(66);
            entries[7]["id"] = json!("hazard-notes");
            entries[11]["draw"] = json!("bmz:lua_draw_callback:42");
            let mut root =
                json!({"value":[{"id":"hazard-notes","ref":2315}], "destination":entries});
            add_compact_layout(&mut root, Layout { rows: 2, top_aligned }).unwrap();
            let entries = root["destination"].as_array().unwrap();
            let compact = entries
                .iter()
                .filter(|d| d["op_expr"][0] != "event_index(40) == 5")
                .collect::<Vec<_>>();
            assert_eq!(compact.len(), 11);
            assert_eq!(compact[0]["dst"][0]["h"], 46);
            assert!(!compact.iter().any(|d| d["id"] == "hazard-notes"));
            let marker = compact.iter().find(|d| d["draw"] == "bmz:lua_draw_callback:42").unwrap();
            assert_eq!(
                marker["dst"][0]["y"].as_f64(),
                Some(if top_aligned { 120.0 } else { 100.0 })
            );
        }
    }
}
