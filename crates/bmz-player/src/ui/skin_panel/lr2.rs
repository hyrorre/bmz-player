//! Skin settings embedded in LR2 select skins (buttons 170..190 / 220..229,
//! text 50 / 51 / 100..119, slider 7). They edit the same profile skin settings as
//! the F1 settings screen.

/// An LR2 skin type with a BMZ skin slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lr2SkinTarget(SkinSlot);

impl Default for Lr2SkinTarget {
    fn default() -> Self {
        Self(SkinSlot::Play7)
    }
}

impl Lr2SkinTarget {
    /// LR2 buttons 170..185 and beatoraja 386..388. KEYCONFIG, SKINSELECT, SOUNDSET, THEME and BATTLE9
    /// have no BMZ skin slot.
    pub(crate) fn from_button(button: i32) -> Option<Self> {
        Some(Self(match button {
            170 => SkinSlot::Play7,
            171 => SkinSlot::Play5,
            172 => SkinSlot::Play14,
            173 => SkinSlot::Play10,
            174 => SkinSlot::Play9,
            175 => SkinSlot::Select,
            176 => SkinSlot::Decide,
            177 => SkinSlot::Result,
            182 => SkinSlot::Battle7,
            183 => SkinSlot::Battle5,
            185 => SkinSlot::CourseResult,
            386 => SkinSlot::Play24,
            387 => SkinSlot::Play48,
            388 => SkinSlot::Battle24,
            _ => return None,
        }))
    }

    pub(crate) fn button(self) -> i32 {
        match self.0 {
            SkinSlot::Play7 => 170,
            SkinSlot::Play5 => 171,
            SkinSlot::Play14 => 172,
            SkinSlot::Play10 => 173,
            SkinSlot::Play9 => 174,
            SkinSlot::Select => 175,
            SkinSlot::Decide => 176,
            SkinSlot::Result => 177,
            SkinSlot::Battle7 => 182,
            SkinSlot::Battle5 => 183,
            SkinSlot::CourseResult => 185,
            SkinSlot::Play24 => 386,
            SkinSlot::Play48 => 387,
            SkinSlot::Battle24 => 388,
            SkinSlot::Play4 | SkinSlot::Play6 | SkinSlot::Play8 => 0,
        }
    }

    pub(crate) fn is_play(self) -> bool {
        self.0.is_play()
    }

    pub(crate) fn settings(self, skin: &SkinConfig) -> Lr2SkinSettings<'_> {
        Lr2SkinSettings {
            path: skin_slot_path(skin, self.0),
            options: slot_options(skin, self.0),
            files: slot_files(skin, self.0),
            numeric: skin.numeric(self.0),
        }
    }

    pub(crate) fn reload_request(self) -> SkinReloadRequest {
        let mut request = SkinReloadRequest::default();
        request_skin_reload(&mut request, self.0, false);
        request
    }

    /// Steps through BMZ's default skin and the installed candidates, wrapping
    /// around like LR2. Options of each skin are kept in the profile history.
    pub(crate) fn cycle_skin(
        self,
        skin: &mut SkinConfig,
        catalog: &SkinCatalog,
        app_paths: &AppPaths,
        direction: i32,
    ) -> bool {
        let candidates = slot_candidates(catalog, self.0);
        let paths: Vec<&str> =
            std::iter::once("").chain(candidates.iter().map(|c| c.path.as_str())).collect();
        let current = skin_slot_path(skin, self.0);
        let index = paths
            .iter()
            .position(|path| *path == current)
            .or_else(|| {
                let current = skin_history_path(app_paths, skin, current);
                paths.iter().position(|path| skin_history_path(app_paths, skin, path) == current)
            })
            .unwrap_or(0);
        let next = paths[step_index(index, paths.len(), direction)].to_string();
        switch_skin_slot(skin, self.0, app_paths, next)
    }
}

pub(crate) struct Lr2SkinSettings<'a> {
    pub(crate) path: &'a str,
    pub(crate) options: &'a BTreeMap<String, String>,
    pub(crate) files: &'a BTreeMap<String, String>,
    pub(crate) numeric: &'a SkinNumericConfig,
}

fn slot_options(skin: &SkinConfig, slot: SkinSlot) -> &BTreeMap<String, String> {
    match slot {
        SkinSlot::Select => &skin.select_options,
        SkinSlot::Decide => &skin.decide_options,
        SkinSlot::Play4 => &skin.play4_options,
        SkinSlot::Play5 => &skin.play5_options,
        SkinSlot::Play6 => &skin.play6_options,
        SkinSlot::Play7 => &skin.play7_options,
        SkinSlot::Play8 => &skin.play8_options,
        SkinSlot::Play9 => &skin.play9_options,
        SkinSlot::Play10 => &skin.play10_options,
        SkinSlot::Play14 => &skin.play14_options,
        SkinSlot::Play24 => &skin.play24_options,
        SkinSlot::Play48 => &skin.play48_options,
        SkinSlot::Battle5 => &skin.battle5_options,
        SkinSlot::Battle7 => &skin.battle7_options,
        SkinSlot::Battle24 => &skin.battle24_options,
        SkinSlot::Result => &skin.result_options,
        SkinSlot::CourseResult => &skin.course_result_options,
    }
}

fn slot_files(skin: &SkinConfig, slot: SkinSlot) -> &BTreeMap<String, String> {
    match slot {
        SkinSlot::Select => &skin.select_files,
        SkinSlot::Decide => &skin.decide_files,
        SkinSlot::Play4 => &skin.play4_files,
        SkinSlot::Play5 => &skin.play5_files,
        SkinSlot::Play6 => &skin.play6_files,
        SkinSlot::Play7 => &skin.play7_files,
        SkinSlot::Play8 => &skin.play8_files,
        SkinSlot::Play9 => &skin.play9_files,
        SkinSlot::Play10 => &skin.play10_files,
        SkinSlot::Play14 => &skin.play14_files,
        SkinSlot::Play24 => &skin.play24_files,
        SkinSlot::Play48 => &skin.play48_files,
        SkinSlot::Battle5 => &skin.battle5_files,
        SkinSlot::Battle7 => &skin.battle7_files,
        SkinSlot::Battle24 => &skin.battle24_files,
        SkinSlot::Result => &skin.result_files,
        SkinSlot::CourseResult => &skin.course_result_files,
    }
}

fn step_index(index: usize, len: usize, direction: i32) -> usize {
    if direction >= 0 { (index + 1) % len } else { (index + len - 1) % len }
}

/// One row of LR2's customize list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lr2SkinItem {
    pub(crate) name: String,
    pub(crate) value: String,
}

/// The customize list of `target`'s current skin with the saved values,
/// falling back to the skin's defaults like the settings screen.
pub(crate) fn lr2_skin_items(
    target: Lr2SkinTarget,
    defs: &SceneSkinDefs,
    skin: &SkinConfig,
    app_paths: &AppPaths,
    text: Localizer,
) -> Vec<Lr2SkinItem> {
    let Lr2SkinSettings { path, options, files, numeric } = target.settings(skin);
    let context = (!defs.filepath.is_empty())
        .then(|| skin_root_path(app_paths, path, &skin.external_access))
        .flatten();
    let locale = text.locale();
    let properties = defs.property.iter().map(|prop| {
        let value = property_selection_name(prop, options);
        Lr2SkinItem {
            name: defs.property_label(&prop.name, locale).to_owned(),
            value: defs.item_label(&prop.name, &value, locale).to_owned(),
        }
    });
    let file_items = defs.filepath.iter().map(|filepath| {
        let candidates = context.as_ref().map(|c| c.choices(&filepath.path)).unwrap_or_default();
        let selected =
            files.get(&filepath.name).cloned().or_else(|| filepath_default(filepath, &candidates));
        Lr2SkinItem {
            name: defs.filepath_label(&filepath.name, locale).to_owned(),
            value: filepath_value_label(
                defs,
                &filepath.name,
                selected.as_deref().unwrap_or_default(),
                &candidates,
                text,
            ),
        }
    });
    let numbers = defs.number.iter().map(|number| Lr2SkinItem {
        name: number.name.clone(),
        value: number.value(&numeric.number).to_string(),
    });
    let anchor = target.0.has_notes_offset_center(defs).then(|| Lr2SkinItem {
        name: tr!(text, "skin-notes-offset-center"),
        value: notes_offset_center_label(numeric.notes_offset_center, text),
    });
    properties.chain(file_items).chain(numbers).chain(anchor).collect()
}

/// Steps the value of customize row `index`, wrapping around like LR2.
/// File selections step through RANDOM and the matching files.
pub(crate) fn lr2_cycle_skin_item(
    target: Lr2SkinTarget,
    defs: &SceneSkinDefs,
    skin: &mut SkinConfig,
    app_paths: &AppPaths,
    index: usize,
    direction: i32,
) -> bool {
    if let Some(prop) = defs.property.get(index) {
        if prop.item.is_empty() {
            return false;
        }
        let options = skin_slot_options_mut(skin, target.0);
        let current = property_selection_name(prop, options);
        let position = prop.item.iter().position(|item| item.name == current).unwrap_or(0);
        let next = prop.item[step_index(position, prop.item.len(), direction)].name.clone();
        // A single choice keeps its value; saving the default would only reload the skin.
        if next == current {
            return false;
        }
        options.insert(prop.name.clone(), next);
        return true;
    }
    if let Some(index) = index.checked_sub(defs.property.len() + defs.filepath.len()) {
        let numeric = skin.numeric(target.0);
        if let Some(number) = defs.number.get(index) {
            let current = number.value(&numeric.number);
            let next = if direction >= 0 {
                if current == number.max { number.min } else { current + 1 }
            } else if current == number.min {
                number.max
            } else {
                current - 1
            };
            if current == next {
                return false;
            }
            skin.numeric.entry(target.0).or_default().number.insert(number.name.clone(), next);
            return true;
        }
        if index == defs.number.len() && target.0.has_notes_offset_center(defs) {
            let current = NOTE_CENTERS
                .iter()
                .position(|value| *value == numeric.notes_offset_center)
                .unwrap_or_default();
            let next = NOTE_CENTERS[step_index(current, NOTE_CENTERS.len(), direction)];
            let values = skin.numeric.entry(target.0).or_default();
            values.notes_offset_center = next;
            if values.is_default() {
                skin.numeric.remove(&target.0);
            }
            return true;
        }
        return false;
    }
    let Some(filepath) = defs.filepath.get(index - defs.property.len()) else {
        return false;
    };
    let Some(context) =
        skin_root_path(app_paths, skin_slot_path(skin, target.0), &skin.external_access)
    else {
        return false;
    };
    let candidates = glob_candidates_for_skin(&context, &filepath.path);
    let values: Vec<String> = std::iter::once(RANDOM_FILE_SELECTION.to_string())
        .chain(candidates.iter().cloned())
        .collect();
    let files = skin_slot_files_mut(skin, target.0);
    let current = files
        .get(&filepath.name)
        .cloned()
        .or_else(|| filepath_default(filepath, &candidates))
        .unwrap_or_default();
    let current = normalize_filepath_selection(&current, &candidates).unwrap_or(current);
    let position = values.iter().position(|value| *value == current).unwrap_or(0);
    let next = values[step_index(position, values.len(), direction)].clone();
    if next == current {
        return false;
    }
    files.insert(filepath.name.clone(), next);
    true
}

use super::catalog::skin_history_path;
use super::*;
