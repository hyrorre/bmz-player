use crate::select_detail_options::DetailOptionDef;
use anyhow::{Context, Result, ensure};
use bmz_render::skin::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(in crate::skin_loader) fn prepare(
    document: &mut SkinDocument,
    skin_path: &Path,
    enabled: bool,
    loaded_sources: Option<&HashSet<&str>>,
) {
    let Some(menu) = document.bmz_detail_menu.take() else {
        return;
    };
    let active = enabled
        && document.skin_type == 5
        && match serde_json::from_value(menu)
            .context("invalid bmzDetailMenu")
            .and_then(|menu| compile(document, menu, loaded_sources))
        {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    path = %skin_path.display(),
                    error = %format_args!("{error:#}"),
                    "using legacy Assist panel"
                );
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
    if !active {
        document.bmz_detail_options_close = false;
    }
}

fn keep(destination: &SkinDestinationDef, active: bool) -> bool {
    if active { !destination.bmz_legacy_assist } else { !destination.bmz_detail_menu_only }
}

fn compile(
    document: &mut SkinDocument,
    menu: SkinDetailMenu,
    loaded_sources: Option<&HashSet<&str>>,
) -> Result<()> {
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

    let enabled_options = document.enabled_options();
    let mut compiler = Compiler {
        document,
        menu: &menu,
        images: document.image_map(),
        destination: Vec::new(),
        text: Vec::new(),
        value: Vec::new(),
        imageset: Vec::new(),
        bindings: HashMap::new(),
        loaded_sources,
        checked_objects: HashSet::new(),
        enabled_options: &enabled_options,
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
    ensure!(
        compiler.destination.iter().any(|entry| matches!(
            entry,
            DestinationListEntry::Single(dst) if dst.timer == Some(22)
        )),
        "detail menu expands to no open rows for the selected skin options"
    );
    for layer in &menu.footer {
        compiler.layer(layer, DETAIL_MENU_FOOTER, None, &[])?;
    }
    for entry in &document.destination {
        let destinations = match entry {
            DestinationListEntry::Single(dst) => std::slice::from_ref(dst.as_ref()),
            DestinationListEntry::Conditional { destinations, .. } => destinations.as_slice(),
        };
        for dst in destinations {
            if dst.bmz_detail_menu_only && dst.id != menu.id {
                compiler.check_object(&dst.id)?;
            }
        }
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

struct Compiler<'a, 's> {
    document: &'a SkinDocument,
    menu: &'a SkinDetailMenu,
    images: HashMap<&'a str, &'a SkinImageDef>,
    destination: Vec<DestinationListEntry>,
    text: Vec<SkinTextDef>,
    value: Vec<SkinValueDef>,
    imageset: Vec<SkinImageSetDef>,
    bindings: HashMap<(String, i32), String>,
    loaded_sources: Option<&'s HashSet<&'s str>>,
    checked_objects: HashSet<String>,
    enabled_options: &'a [i32],
}

impl Compiler<'_, '_> {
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
        ensure!(
            !layer.choices || !self.menu.choice_positions.is_empty(),
            "detail candidate layer needs choicePositions"
        );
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
                    .filter(|_| !overscan || self.menu.overscan_close)
                    .map(|dst| (false, dst)),
            ) {
                if destination_animation_frames(&base.dst, self.enabled_options).next().is_none() {
                    continue;
                }
                ensure!(
                    self.destination.len() < 16_384,
                    "too many expanded detail menu destinations"
                );
                ensure!(!base.id.is_empty(), "detail layer needs an id");
                let mut dst = base.clone();
                self.check_object(&dst.id)?;
                if let Some(field) = layer.bind {
                    dst.id = self.bind(&dst.id, field, slot, choice)?;
                }
                dst.op.extend([SKIN_OPTION_DETAIL_OPTIONS_BASE, if opening { 22 } else { -22 }]);
                if !footer {
                    dst.op.push(DetailMenuField::Present.binding(slot, None));
                    dst.bmz_detail_scroll = self.menu.step;
                    dst.bmz_detail_raise = [column, self.menu.raise];
                    dst.detail_menu_center = Some(self.menu.center);
                    dst.detail_menu_origin = [x, y];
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
                settle_overscan(
                    &mut dst,
                    if opening && overscan { self.menu.overscan_start } else { 0 },
                    self.enabled_options,
                )?;
                self.destination.push(DestinationListEntry::Single(Box::new(dst)));
            }
        }
        Ok(())
    }

    fn check_object(&mut self, id: &str) -> Result<()> {
        if self.checked_objects.contains(id) {
            return Ok(());
        }
        let document = self.document;
        let is_chart_source = |source: &str| {
            matches!(source, SKIN_SOURCE_STAGEFILE | SKIN_SOURCE_BACKBMP | SKIN_SOURCE_BANNER)
        };
        let check_source = |source: &str| -> Result<()> {
            // src=-1 is also used for intentional texture-free hit targets.
            ensure!(
                source == "-1"
                    || is_chart_source(source)
                    || self.loaded_sources.is_none_or(|sources| sources.contains(source)),
                "detail object {id} needs unavailable source {source}"
            );
            Ok(())
        };
        let check_image = |image: &SkinImageDef| {
            if let Some(animation) = &image.qwilight_animation {
                animation.sources.iter().try_for_each(|source| check_source(source))
            } else {
                check_source(&image.src)
            }
        };
        let direct_source = id
            .parse::<i32>()
            .ok()
            .filter(|id| *id < 0)
            .and_then(i32::checked_neg)
            .map(|id| id.to_string());
        if let Some(src) = direct_source
            .filter(|src| is_chart_source(src) || document.source.iter().any(|def| def.id == *src))
        {
            check_source(&src)?;
        } else if let Some(image) = self.images.get(id) {
            check_image(image)?;
        } else if let Some(set) = document.imageset.iter().find(|def| def.id == id) {
            let mut has_image = false;
            for image_id in &set.images {
                if let Some(image) = self.images.get(image_id.as_str()) {
                    check_image(image)?;
                    has_image = true;
                } else {
                    ensure!(
                        matches!(image_id.as_str(), "" | "-1"),
                        "unknown detail image {image_id}"
                    );
                }
            }
            ensure!(has_image, "detail image set {id} has no images");
        } else if let Some(source) = document
            .value
            .iter()
            .find(|def| def.id == id)
            .map(|def| &def.src)
            .or_else(|| document.graph.iter().find(|def| def.id == id).map(|def| &def.src))
            .or_else(|| document.slider.iter().find(|def| def.id == id).map(|def| &def.src))
            .or_else(|| {
                document
                    .hidden_cover
                    .iter()
                    .chain(&document.lift_cover)
                    .find(|def| def.id == id)
                    .map(|def| &def.src)
            })
        {
            check_source(source)?;
        } else {
            macro_rules! has_id {
                ($($field:ident),+) => { $(document.$field.iter().any(|def| def.id == id))||+ };
            }
            ensure!(
                matches!(id, "-110" | "-111")
                    || has_id!(
                        panel,
                        text,
                        lr2_charts,
                        judge,
                        hiterror_visualizer,
                        qwilight_visualizer,
                        timingvisualizer,
                        timingdistributiongraph,
                        gaugegraph,
                        judgegraph,
                        bpmgraph,
                        pmchara,
                        bga
                    )
                    || document.gauge.as_ref().is_some_and(|def| def.id == id)
                    || document.gauges.iter().any(|def| def.id == id),
                "unknown detail destination {id}"
            );
        }
        self.checked_objects.insert(id.to_owned());
        Ok(())
    }

    fn bind(
        &mut self,
        id: &str,
        field: DetailMenuField,
        slot: usize,
        choice: Option<usize>,
    ) -> Result<String> {
        let reference = field.binding(slot, choice);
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
            def.constant_text.clear();
            def.value_expr.clear();
            def.judge_region = None;
            def.judge_timing_region = None;
            def.number_ref = (def.number_ref.is_some()
                && matches!(
                    field,
                    DetailMenuField::ItemId
                        | DetailMenuField::Category
                        | DetailMenuField::Value
                        | DetailMenuField::Scope
                        | DetailMenuField::ChoiceCount
                        | DetailMenuField::ValueIndex
                        | DetailMenuField::Min
                        | DetailMenuField::Max
                        | DetailMenuField::Step
                        | DetailMenuField::ChoiceValue
                ))
            .then_some(reference);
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

fn settle_overscan(
    destination: &mut SkinDestinationDef,
    overscan_start: i32,
    enabled_options: &[i32],
) -> Result<()> {
    if overscan_start == 0 {
        return Ok(());
    }
    // Resolve the same option-dependent timeline as the visible slots before
    // skipping the entrance animation for an auxiliary slot.
    let mut settled = None;
    let mut remaining = Vec::new();
    let mut time = 0;
    for frame in destination_animation_frames(&destination.dst, enabled_options) {
        time = frame.time.unwrap_or(time);
        if time > overscan_start {
            remaining.push(SkinDstEntry::Frame(*frame));
        } else if let Some(previous) = &mut settled {
            inherit_frame(previous, *frame);
        } else {
            settled = Some(*frame);
        }
    }
    let mut frame = settled.context("missing settled detail menu frame")?;
    frame.time = Some(overscan_start);
    remaining.insert(0, SkinDstEntry::Frame(frame));
    destination.dst = remaining;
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
            "image": [{"id":"hit","src":-1}],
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
        prepare(&mut disabled, Path::new("select.json"), false, None);
        assert!(!disabled.uses_detail_options());
        assert!(
            matches!(&disabled.destination[..], [DestinationListEntry::Single(dst)] if dst.id == "legacy")
        );

        prepare(&mut document, Path::new("select.json"), true, None);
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
        assert_eq!(choice.detail_menu_origin, [90, -216]);
        assert!(matches!(&choice.dst[0], SkinDstEntry::Frame(frame)
            if frame.x == Some(30) && frame.y == Some(55)));
    }

    #[test]
    fn detail_menu_invalid_definition_leaves_legacy_destinations() {
        let mut document: SkinDocument = serde_json::from_value(json!({
            "type":5, "bmzDetailOptions":1, "bmzDetailOptionsNumbers":true,
            "destination":[{"id":"legacy","bmzLegacyAssist":true},{"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu":{"id":"menu","slots":4,"center":4,"step":[54,0],"rows":[]}
        })).unwrap();
        prepare(&mut document, Path::new("select.json"), true, None);
        assert!(!document.uses_detail_options());
        assert!(document.detail_menu_layout.is_none());
        assert!(
            matches!(&document.destination[..], [DestinationListEntry::Single(dst)] if dst.id == "legacy")
        );
    }
}
