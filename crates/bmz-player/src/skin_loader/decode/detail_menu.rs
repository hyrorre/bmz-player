use crate::select_detail_options::DetailOptionDef;
use anyhow::{Context, Result, ensure};
use bmz_render::skin::*;
use std::collections::{HashMap, HashSet};

pub(in crate::skin_loader) fn prepare(document: &mut SkinDocument, enabled: bool) {
    let Some(menu) = document.bmz_detail_menu.take() else {
        return;
    };
    let active = enabled
        && document.skin_type == 5
        && match serde_json::from_value(menu)
            .context("invalid bmzDetailMenu")
            .and_then(|menu| compile(document, menu))
        {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "using legacy Assist panel");
                false
            }
        };
    document.destination.retain_mut(|entry| match entry {
        DestinationListEntry::Single(destination) => keep(destination, active),
        DestinationListEntry::Conditional { destinations, .. } => {
            destinations.retain(|destination| keep(destination, active));
            !destinations.is_empty()
        }
    });
    document.bmz_detail_options = u32::from(active);
    document.bmz_detail_options_numbers = active;
}

fn keep(destination: &SkinDestinationDef, active: bool) -> bool {
    if active { !destination.bmz_legacy_assist } else { !destination.bmz_detail_menu_only }
}

fn compile(document: &mut SkinDocument, menu: SkinDetailMenu) -> Result<()> {
    ensure!((1..=DETAIL_MENU_MAX_SLOTS).contains(&menu.slots), "invalid detail menu slots");
    ensure!(menu.center < menu.slots, "detail menu center is outside the visible slots");
    ensure!(menu.step != [0, 0], "detail menu step must move the row");
    ensure!(!menu.rows.is_empty(), "detail menu has no row layers");
    ensure!(menu.overscan_start >= 0, "detail menu overscanStart cannot be negative");
    ensure!(menu.choice_positions.len() <= DETAIL_MENU_MAX_CHOICES, "too many choice positions");
    let mut markers = document.destination.iter().enumerate().filter_map(|(index, entry)| {
        matches!(entry, DestinationListEntry::Single(dst) if dst.id == menu.id).then_some(index)
    });
    let marker = markers.next().context("missing detail menu destination marker")?;
    ensure!(markers.next().is_none(), "duplicate detail menu destination marker");

    let keys: HashSet<_> = menu
        .rows
        .iter()
        .filter(|layer| !layer.key.is_empty())
        .map(|layer| layer.key.as_str())
        .collect();
    ensure!(
        keys.len() == menu.rows.iter().filter(|layer| !layer.key.is_empty()).count(),
        "duplicate detail menu layer key"
    );
    let mut items_seen = HashSet::new();
    for item in &menu.items {
        ensure!(items_seen.insert(item.id), "duplicate detail menu item {}", item.id);
        ensure!(
            item.replace.keys().all(|key| keys.contains(key.as_str())),
            "unknown detail menu layer key for item {}",
            item.id
        );
    }

    let mut compiler = Compiler {
        document,
        menu: &menu,
        destination: Vec::new(),
        text: Vec::new(),
        value: Vec::new(),
        imageset: Vec::new(),
        bindings: HashMap::new(),
    };
    for slot in 0..menu.slots + 2 {
        for layer in &menu.rows {
            let overrides: Vec<_> = menu
                .items
                .iter()
                .filter_map(|item| item.replace.get(&layer.key).map(|layer| (item.id, layer)))
                .collect();
            let except: Vec<_> = overrides.iter().map(|&(id, _)| id).collect();
            compiler.layer(layer, slot, None, &except)?;
            for (id, layer) in overrides {
                compiler.layer(layer, slot, Some(id), &[])?;
            }
        }
    }
    for layer in &menu.footer {
        compiler.layer(layer, DETAIL_MENU_FOOTER, None, &[])?;
    }
    let Compiler { text, value, imageset, destination, .. } = compiler;
    document.bmz_detail_options_close = destination
        .iter()
        .any(|entry| matches!(entry, DestinationListEntry::Single(dst) if dst.timer == Some(32)));
    document.destination.splice(marker..=marker, destination);
    document.text.extend(text);
    document.value.extend(value);
    document.imageset.extend(imageset);
    let mut seen = HashSet::new();
    document.detail_menu_layout = Some(DetailMenuLayout {
        slots: menu.slots,
        center: menu.center,
        order: menu
            .order
            .into_iter()
            .filter(|&id| DetailOptionDef::by_id(id).is_some() && seen.insert(id))
            .collect(),
    });
    Ok(())
}

struct Compiler<'a> {
    document: &'a SkinDocument,
    menu: &'a SkinDetailMenu,
    destination: Vec<DestinationListEntry>,
    text: Vec<SkinTextDef>,
    value: Vec<SkinValueDef>,
    imageset: Vec<SkinImageSetDef>,
    bindings: HashMap<(String, i32), String>,
}

impl Compiler<'_> {
    fn layer(
        &mut self,
        layer: &DetailMenuLayer,
        slot: usize,
        item: Option<i64>,
        except_items: &[i64],
    ) -> Result<()> {
        use DetailMenuAction::*;
        let footer = slot == DETAIL_MENU_FOOTER;
        let overscan = !footer && slot >= self.menu.slots;
        ensure!(
            !footer || (!layer.choices && layer.action.is_none()),
            "invalid detail footer layer"
        );
        if let Some(action) = layer.action {
            ensure!(layer.choices == (action == Choose), "invalid detail menu action for layer");
        }
        let positions: &[[i32; 2]] =
            if layer.choices { &self.menu.choice_positions } else { &[[0, 0]] };
        for (index, [x, y]) in positions.iter().copied().enumerate() {
            let choice = layer.choices.then_some(index);
            let column = if footer {
                0
            } else if slot == self.menu.slots {
                -1
            } else if overscan {
                self.menu.slots as i32
            } else {
                slot as i32
            };
            let [dx, dy] = self.menu.step;
            let (x, y) = if footer {
                (x, y)
            } else {
                (
                    x.saturating_add(dx.saturating_mul(column)),
                    y.saturating_add(dy.saturating_mul(column)),
                )
            };
            for (opening, base) in std::iter::once((true, &layer.open)).chain(
                layer
                    .close
                    .as_ref()
                    .filter(|_| layer.action.is_none() && (!overscan || self.menu.overscan_close))
                    .map(|dst| (false, dst)),
            ) {
                ensure!(
                    self.destination.len() < 16_384,
                    "too many expanded detail menu destinations"
                );
                let mut dst = base.clone();
                ensure!(!dst.id.is_empty() && !dst.dst.is_empty(), "detail layer needs id and dst");
                if let Some(field) = layer.bind {
                    dst.id = self.bind(&dst.id, field.binding(slot, choice))?;
                }
                dst.op.extend([SKIN_OPTION_DETAIL_OPTIONS_BASE, if opening { 22 } else { -22 }]);
                if !footer {
                    dst.op.push(DetailMenuField::Present.binding(slot, None));
                    dst.bmz_detail_scroll = self.menu.step;
                    dst.bmz_detail_raise = [column, self.menu.raise];
                    dst.detail_menu_center = Some(self.menu.center);
                }
                if choice.is_some() {
                    dst.op.push(DetailMenuField::ChoicePresent.binding(slot, choice));
                }
                if let Some(field) = match layer.action {
                    Some(Choose) => Some(DetailMenuField::ChoiceEditable),
                    Some(Decrease) => Some(DetailMenuField::CanDecrease),
                    Some(Increase) => Some(DetailMenuField::CanIncrease),
                    _ => None,
                } {
                    dst.op.push(field.binding(slot, choice));
                }
                dst.op.extend(layer.when.iter().map(|field| field.binding(slot, choice)));
                dst.op.extend(layer.unless.iter().map(|field| -field.binding(slot, choice)));
                if !layer.categories.is_empty() || item.is_some() || !except_items.is_empty() {
                    dst.detail_menu_predicate = Some(DetailMenuPredicate {
                        slot,
                        categories: layer.categories.clone(),
                        item,
                        except_items: except_items.to_vec(),
                    });
                }
                dst.timer = Some(if opening { 22 } else { 32 });
                dst.clickable = Some(opening && layer.action.is_some());
                dst.act = layer.action.filter(|_| opening).map(|action| action.event(slot, choice));
                place(
                    &mut dst,
                    x,
                    y,
                    if opening && overscan { self.menu.overscan_start } else { 0 },
                )?;
                self.destination.push(DestinationListEntry::Single(Box::new(dst)));
            }
        }
        Ok(())
    }

    fn bind(&mut self, id: &str, reference: i32) -> Result<String> {
        let key = (id.to_owned(), reference);
        if let Some(bound) = self.bindings.get(&key) {
            return Ok(bound.clone());
        }
        let bound = format!("__bmz_detail_{}_{}", self.menu.id, self.bindings.len());
        ensure!(
            !self.document.text.iter().any(|def| def.id == bound)
                && !self.document.value.iter().any(|def| def.id == bound)
                && !self.document.imageset.iter().any(|def| def.id == bound)
                && !self.document.image.iter().any(|def| def.id == bound)
                && !self.document.panel.iter().any(|def| def.id == bound),
            "duplicate generated detail layer id"
        );
        if let Some(def) = self.document.text.iter().find(|def| def.id == id) {
            let mut def = def.clone();
            def.id = bound.clone();
            def.ref_id = reference;
            def.value = None;
            if def.number_ref.is_some() {
                def.number_ref = Some(reference);
            }
            self.text.push(def);
        } else if let Some(def) = self.document.value.iter().find(|def| def.id == id) {
            let mut def = def.clone();
            def.id = bound.clone();
            def.ref_id = reference;
            def.value = None;
            def.expr.clear();
            def.value_expr.clear();
            self.value.push(def);
        } else if let Some(def) = self.document.imageset.iter().find(|def| def.id == id) {
            let mut def = def.clone();
            def.id = bound.clone();
            def.value = Some(SkinPropertyValue::Id(reference));
            self.imageset.push(def);
        } else {
            anyhow::bail!("unknown detail binding target {id}");
        }
        self.bindings.insert(key, bound.clone());
        Ok(bound)
    }
}

fn place(destination: &mut SkinDestinationDef, x: i32, y: i32, overscan_start: i32) -> Result<()> {
    if overscan_start != 0 {
        // Only the settled part of the entrance belongs to an auxiliary slot.
        let mut settled = None;
        destination.dst.retain_mut(|entry| {
            let SkinDstEntry::Frame(frame) = entry else { return true };
            if frame.time.unwrap_or(0) > overscan_start {
                return true;
            }
            let frame = *frame;
            if let Some(prev) = &mut settled {
                inherit_frame(prev, frame);
            } else {
                settled = Some(frame);
            }
            false
        });
        let mut frame = settled.context("missing settled detail menu frame")?;
        frame.time = Some(overscan_start);
        destination.dst.insert(0, SkinDstEntry::Frame(frame));
    }
    for entry in &mut destination.dst {
        let frames = match entry {
            SkinDstEntry::Frame(frame) => std::slice::from_mut(frame),
            SkinDstEntry::Conditional { frames, .. } => frames.as_mut_slice(),
        };
        for frame in frames {
            frame.x = frame.x.map(|v| v.saturating_add(x));
            frame.y = frame.y.map(|v| v.saturating_add(y));
            frame.clip_x = frame.clip_x.map(|v| v.saturating_add(x));
            frame.clip_y = frame.clip_y.map(|v| v.saturating_add(y));
        }
    }
    Ok(())
}

fn inherit_frame(previous: &mut SkinAnimationDef, frame: SkinAnimationDef) {
    macro_rules! update {
        ($($field:ident),+) => { $(previous.$field = frame.$field.or(previous.$field);)+ };
    }
    update!(
        lr2_style, time, x, y, w, h, clip_x, clip_y, clip_w, clip_h, h_expr, acc, a, r, g, b, angle
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detail_menu_compiles_even_slots_layers_and_item_overrides() {
        let mut document: SkinDocument = serde_json::from_value(json!({
            "type": 5,
            "text": [{"id":"label","size":20}, {"id":"special","size":24}],
            "destination": [{"id":"legacy","bmzLegacyAssist":true}, {"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu": {
                "id":"menu", "slots":4, "center":0, "step":[0,-54],
                "order":[201,99999,104,201],
                "choicePositions":[[0,0],[90,0]],
                "rows":[
                    {"key":"label", "bind":"label", "open":{"id":"label","dst":[{"x":4,"y":55,"w":90,"h":52}]}},
                    {"choices":true,"action":"choose", "open":{"id":"hit","dst":[{"x":30,"y":55,"w":90,"h":52}]}}
                ],
                "items":[{"id":201,"replace":{"label":{
                    "bind":"label", "open":{"id":"special","dst":[{"x":4,"y":55,"w":90,"h":52}]}
                }}}]
            }
        })).unwrap();
        let mut disabled = document.clone();
        prepare(&mut disabled, false);
        assert!(!disabled.uses_detail_options());
        assert!(
            matches!(&disabled.destination[..], [DestinationListEntry::Single(dst)] if dst.id == "legacy")
        );

        prepare(&mut document, true);
        let layout = document.detail_menu_layout.unwrap();
        assert_eq!([layout.slots, layout.center], [4, 0]);
        assert_eq!(layout.order, [201, 104]);
        assert_eq!(document.destination.len(), 6 * 4);
        let DestinationListEntry::Single(common) = &document.destination[0] else { panic!() };
        let DestinationListEntry::Single(special) = &document.destination[1] else { panic!() };
        assert_eq!(common.detail_menu_predicate.as_ref().unwrap().except_items, [201]);
        assert_eq!(special.detail_menu_predicate.as_ref().unwrap().item, Some(201));
        let DestinationListEntry::Single(choice) = &document.destination[23] else { panic!() };
        assert_eq!(
            DetailMenuAction::from_event(choice.act.unwrap()),
            Some((5, Some(1), DetailMenuAction::Choose))
        );
        assert!(matches!(&choice.dst[0], SkinDstEntry::Frame(frame)
            if frame.x == Some(120) && frame.y == Some(-161)));
    }

    #[test]
    fn detail_menu_invalid_definition_leaves_legacy_destinations() {
        let mut document: SkinDocument = serde_json::from_value(json!({
            "type":5, "bmzDetailOptions":1, "bmzDetailOptionsNumbers":true,
            "destination":[{"id":"legacy","bmzLegacyAssist":true},{"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu":{"id":"menu","slots":4,"center":4,"step":[54,0],"rows":[]}
        })).unwrap();
        prepare(&mut document, true);
        assert!(!document.uses_detail_options());
        assert!(document.detail_menu_layout.is_none());
        assert!(
            matches!(&document.destination[..], [DestinationListEntry::Single(dst)] if dst.id == "legacy")
        );
    }
}
