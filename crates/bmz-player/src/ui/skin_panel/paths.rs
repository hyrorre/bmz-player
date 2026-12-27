pub(in crate::ui) struct SkinUiPathContext {
    package: Option<bmz_skin::SkinPathContext>,
    // Cache labels only. The loader validates the selected path again.
    choices: std::cell::RefCell<BTreeMap<String, std::sync::Arc<[String]>>>,
}

pub(in crate::ui) struct SkinUiAccess<'a> {
    pub paths: &'a AppPaths,
    pub grants: &'a BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
}

/// スキン設定 UI で使う package-aware path context のスロット別キャッシュ。
///
/// Lua skin の context 構築は entry と library root の canonicalize を伴うため、
/// 同じスキンを表示している間は毎フレーム作り直さない。
#[derive(Default)]
pub(in crate::ui) struct SkinUiPathCache {
    entries: BTreeMap<&'static str, (String, Option<SkinUiPathContext>)>,
    access: BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
    roots: Vec<PathBuf>,
    bundled_origin_hidden: Option<(PathBuf, PathBuf, bool)>,
    #[cfg(test)]
    bundled_origin_checks: usize,
}

impl SkinUiPathCache {
    pub(in crate::ui) fn clear(&mut self) {
        self.entries.clear();
        self.bundled_origin_hidden = None;
    }

    /// `AppPaths::hides_bundled_skin_label` の `canonicalize` を毎フレーム繰り返さない。
    pub(in crate::ui) fn hides_bundled_skin_label(&mut self, app_paths: &AppPaths) -> bool {
        if let Some((resource_dir, data_dir, hidden)) = &self.bundled_origin_hidden
            && resource_dir == &app_paths.resource_dir
            && data_dir == &app_paths.data_dir
        {
            return *hidden;
        }
        let hidden = app_paths.hides_bundled_skin_label();
        self.bundled_origin_hidden =
            Some((app_paths.resource_dir.clone(), app_paths.data_dir.clone(), hidden));
        #[cfg(test)]
        {
            self.bundled_origin_checks += 1;
        }
        hidden
    }

    #[cfg(test)]
    pub(in crate::ui) fn bundled_origin_checks(&self) -> usize {
        self.bundled_origin_checks
    }

    pub(in crate::ui) fn get_or_resolve(
        &mut self,
        slot: SkinSlot,
        app_paths: &AppPaths,
        skin_path: &str,
        access: &BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
    ) -> Option<&SkinUiPathContext> {
        // Compare configured names without canonicalizing roots every frame.
        let roots = vec![app_paths.data_dir.join("skins"), app_paths.resource_dir.join("skins")];
        if self.access != *access || self.roots != roots {
            self.clear();
            self.access.clone_from(access);
            self.roots = roots;
        }
        let key = slot.defs_header_id();
        let needs_refresh =
            self.entries.get(key).is_none_or(|(cached_path, _)| cached_path != skin_path);
        if needs_refresh {
            let context = skin_root_path(app_paths, skin_path, access);
            self.entries.insert(key, (skin_path.to_string(), context));
        }
        self.entries.get(key).and_then(|(_, context)| context.as_ref())
    }
}

impl SkinUiPathContext {
    pub(super) fn choices(&self, pattern: &str) -> std::sync::Arc<[String]> {
        if let Some(values) = self.choices.borrow().get(pattern) {
            return values.clone();
        }
        let values: std::sync::Arc<[String]> = glob_candidates_for_skin(self, pattern).into();
        self.choices.borrow_mut().insert(pattern.to_owned(), values.clone());
        values
    }

    #[cfg(test)]
    pub(in crate::ui) fn legacy(root: &Path) -> Self {
        Self {
            package: bmz_skin::SkinPathContext::for_directory(root).ok(),
            choices: Default::default(),
        }
    }

    #[cfg(test)]
    pub(in crate::ui) fn package(_root: &Path, package: bmz_skin::SkinPathContext) -> Self {
        Self { package: Some(package), choices: Default::default() }
    }
}

#[cfg(test)]
#[test]
fn resource_case_choices_refresh_with_the_skin_ui_context() {
    let root = tempfile::tempdir().unwrap();
    let context = SkinUiPathContext::legacy(root.path());
    let empty = context.choices("*.png");
    assert!(empty.is_empty());
    std::fs::write(root.path().join("Blue.PnG"), []).unwrap();
    assert!(std::sync::Arc::ptr_eq(&empty, &context.choices("*.png")));
    let fresh = SkinUiPathContext::legacy(root.path());
    assert_eq!(&*fresh.choices("*.png"), &["Blue.png"]);
    let candidates = vec!["dir/BLUE.png".to_string(), "dir/Blue.png".to_string()];
    assert_eq!(normalize_filepath_selection("Blue.png", &candidates), Some(candidates[1].clone()));
}

/// スキンパス文字列から設定 UI 用のパス context を得る。
pub(in crate::ui) fn skin_root_path(
    app_paths: &AppPaths,
    skin_path: &str,
    access: &BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
) -> Option<SkinUiPathContext> {
    let trimmed = skin_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = app_paths.resolve_path_ref(trimmed).ok()?;
    let context = app_paths.skin_path_context_with_access(access, &path).ok()?;
    let package = Some(context);
    Some(SkinUiPathContext { package, choices: Default::default() })
}

pub(in crate::ui) fn glob_candidates_for_skin(
    context: &SkinUiPathContext,
    pattern: &str,
) -> Vec<String> {
    match &context.package {
        Some(package) => package.wildcard_candidate_values(pattern).unwrap_or_default(),
        None => Vec::new(),
    }
}

/// `pattern` (スキンルート相対、末尾要素にワイルドカード `*` を 1 個まで) に
/// マッチするファイルの相対パス一覧を返す。
///
/// beatoraja の `path|filter|` 形式の `|...|` 接尾辞 (lanecover などの
/// アセット用途タグ) は対象ファイル名には含まれないので、列挙前に取り除く。
#[cfg(test)]
pub(in crate::ui) fn glob_candidates(root: &Path, pattern: &str) -> Vec<String> {
    bmz_skin::SkinPathContext::for_directory(root)
        .and_then(|context| context.wildcard_candidate_values(pattern))
        .unwrap_or_default()
}

pub(in crate::ui) fn normalize_filepath_selection(
    selected: &str,
    candidates: &[String],
) -> Option<String> {
    if selected.is_empty() || selected == RANDOM_FILE_SELECTION {
        return None;
    }
    let normalized = selected.replace('\\', "/");
    if candidates.iter().any(|candidate| candidate == &normalized) {
        return (normalized != selected).then_some(normalized);
    }
    if normalized.contains('/') {
        return candidates.iter().find(|path| path.eq_ignore_ascii_case(&normalized)).cloned();
    }
    candidates
        .iter()
        .find(|candidate| filepath_selection_label(candidate) == normalized)
        .or_else(|| {
            candidates.iter().find(|candidate| {
                filepath_selection_label(candidate).eq_ignore_ascii_case(normalized.as_str())
            })
        })
        .cloned()
}

pub(in crate::ui) fn filepath_selection_label(value: &str) -> &str {
    let slash = value.rfind('/').into_iter().chain(value.rfind('\\')).max();
    match slash {
        Some(index) if index + 1 < value.len() => &value[index + 1..],
        _ => value,
    }
}

/// Resolve a displayed selection through the existing path normalization only.
/// The label never participates in choosing or saving a file.
pub(super) fn filepath_value_label(
    defs: &SceneSkinDefs,
    name: &str,
    selected: &str,
    candidates: impl FnOnce() -> std::sync::Arc<[String]>,
    text: Localizer,
) -> String {
    match selected {
        "" => tr!(text, "skin-file-none"),
        RANDOM_FILE_SELECTION => tr!(text, "skin-file-random"),
        value => {
            // Only legacy selections need a directory scan to find their label key.
            let normalized = defs.filepath_labels.get(name).and_then(|labels| {
                if labels.items.is_empty() || labels.items.contains_key(value) {
                    return None;
                }
                normalize_filepath_selection(value, &candidates())
            });
            defs.filepath_item_label(name, normalized.as_deref().unwrap_or(value), text.locale())
                .to_owned()
        }
    }
}

fn filepath_selection_index(selected: &str, candidates: &[String]) -> Option<usize> {
    if selected == RANDOM_FILE_SELECTION {
        return Some(0);
    }
    let normalized = normalize_filepath_selection(selected, candidates)
        .unwrap_or_else(|| selected.replace('\\', "/"));
    candidates.iter().position(|candidate| candidate == &normalized).map(|index| index + 1)
}

/// ファイル選択は「ランダム」を先頭とし、その後ろに glob 候補を並べる。
pub(in crate::ui) fn previous_filepath_selection(
    selected: &str,
    candidates: &[String],
) -> Option<String> {
    let index = filepath_selection_index(selected, candidates)?.checked_sub(1)?;
    if index == 0 {
        Some(RANDOM_FILE_SELECTION.to_string())
    } else {
        candidates.get(index - 1).cloned()
    }
}

pub(in crate::ui) fn next_filepath_selection(
    selected: &str,
    candidates: &[String],
) -> Option<String> {
    let index = filepath_selection_index(selected, candidates)?.checked_add(1)?;
    candidates.get(index - 1).cloned()
}

/// property の既定選択肢名。beatoraja と同じく `def` が item name と一致する
/// ときだけ採用し、未指定/不一致なら先頭 item を使う。
pub(in crate::ui) fn property_default(prop: &SkinPropertyDef) -> String {
    prop.default_item().map(|item| item.name.clone()).unwrap_or_default()
}

pub(in crate::ui) fn property_selection_name(
    prop: &SkinPropertyDef,
    options: &BTreeMap<String, String>,
) -> String {
    prop.selected_item(options.get(&prop.name).map(String::as_str))
        .map(|item| item.name.clone())
        .unwrap_or_default()
}

pub(in crate::ui) fn property_selection_is_valid(prop: &SkinPropertyDef, selected: &str) -> bool {
    prop.selection_index(selected).is_some()
}

pub(in crate::ui) fn previous_property_selection<'a>(
    prop: &'a SkinPropertyDef,
    selected: &str,
) -> Option<&'a str> {
    let index = prop.selection_index(selected)?.checked_sub(1)?;
    Some(prop.item.get(index)?.name.as_str())
}

pub(in crate::ui) fn next_property_selection<'a>(
    prop: &'a SkinPropertyDef,
    selected: &str,
) -> Option<&'a str> {
    let index = prop.selection_index(selected)?.checked_add(1)?;
    Some(prop.item.get(index)?.name.as_str())
}

pub(in crate::ui) fn filepath_default(
    filepath: &SkinFilepathDef,
    candidates: &[String],
) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    // def が "Random" のときは具体ファイルへ固定せず、ランダム番兵を既定にする
    // (beatoraja の def="Random" 相当)。
    if filepath.def.eq_ignore_ascii_case(RANDOM_FILE_SELECTION) {
        return Some(RANDOM_FILE_SELECTION.to_string());
    }
    if !filepath.def.is_empty()
        && let Some(candidate) =
            candidates.iter().find(|candidate| filename_matches_def(candidate, &filepath.def))
    {
        return Some(candidate.clone());
    }
    if filepath.def.is_empty()
        && let Some(candidate) =
            candidates.iter().find(|candidate| filename_matches_def(candidate, "default"))
    {
        return Some(candidate.clone());
    }
    candidates.first().cloned()
}

pub(in crate::ui) fn filename_matches_def(candidate: &str, def: &str) -> bool {
    let file_name = Path::new(candidate).file_name().and_then(|name| name.to_str()).unwrap_or("");
    if file_name.eq_ignore_ascii_case(def) {
        return true;
    }
    let stem = Path::new(file_name).file_stem().and_then(|stem| stem.to_str()).unwrap_or(file_name);
    if stem.eq_ignore_ascii_case(def) {
        return true;
    }
    filepath_def_acronym(def).is_some_and(|acronym| {
        let stem_lower = stem.to_ascii_lowercase();
        let acronym_lower = acronym.to_ascii_lowercase();
        stem_lower == acronym_lower || stem_lower.starts_with(&acronym_lower)
    })
}

pub(in crate::ui) fn filepath_def_acronym(def: &str) -> Option<String> {
    if !def.contains('-') {
        return None;
    }
    let acronym = def
        .split('-')
        .filter_map(|part| part.chars().find(|ch| ch.is_ascii_alphanumeric()))
        .collect::<String>();
    (!acronym.is_empty()).then_some(acronym)
}
use super::*;
