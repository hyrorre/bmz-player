use super::schema::{
    default_base_hispeed, default_classic_hispeed_step, default_floating_hispeed_step,
    default_floating_policy,
};
use super::*;
use crate::paths::AppPaths;
use bmz_skin::SkinNumericConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinSlot {
    Select,
    Decide,
    Play4,
    Play5,
    Play6,
    Play7,
    Play8,
    Play9,
    Play10,
    Play14,
    Play24,
    Play48,
    Battle5,
    Battle7,
    Battle24,
    Result,
    CourseResult,
}

impl SkinSlot {
    pub fn is_play(self) -> bool {
        !matches!(self, Self::Select | Self::Decide | Self::Result | Self::CourseResult)
    }
}

/// スキン設定。スキンはプロファイルごとに切り替えられる。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkinConfig {
    /// Explicit per-entry grants. Legacy path strings alone grant no access.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub external_access: BTreeMap<String, SkinAccessGrant>,
    /// 選曲画面スキンのパス。
    /// 空文字列なら bmz の固定描画を使用。
    /// `.json` / `.lr2skin` で終わるパスは beatoraja スキンとして扱う。
    #[serde(default)]
    pub select: String,
    /// 決定画面スキンのパス。
    /// 空文字列ならプレイ開始前もプレイスキン側の描画を使用。
    /// `.json` / `.luaskin` / `.lua` / `.lr2skin` で終わるパスは beatoraja スキンとして扱う。
    #[serde(default)]
    pub decide: String,
    /// 5K プレイ画面スキンのパス。
    /// 空文字列なら内蔵デフォルトスキンを使用。
    /// `.json` / `.luaskin` / `.lua` / `.lr2skin` で終わるパスは beatoraja スキンとして扱う。
    #[serde(default)]
    pub play5: String,
    /// 4K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play4: String,
    /// 6K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play6: String,
    /// 7K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play7: String,
    /// 8K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play8: String,
    /// 10K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play10: String,
    /// 14K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play14: String,
    /// 24K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play24: String,
    /// 48K プレイ画面スキンのパス。フォーマットは [`play5`] と同じ。
    #[serde(default)]
    pub play48: String,
    /// 5K Battle (beatoraja skin type 13) のプレイ画面スキン。
    #[serde(default)]
    pub battle5: String,
    /// 7K Battle (beatoraja skin type 12) のプレイ画面スキン。
    #[serde(default)]
    pub battle7: String,
    /// 24K Battle (beatoraja skin type 18) のプレイ画面スキン。
    #[serde(default)]
    pub battle24: String,
    /// 9K プレイ画面スキンのパス (PMS / Pop'n)。フォーマットは [`play5`] と同じ。
    /// 空文字列なら内蔵デフォルトスキンを使用。
    #[serde(default)]
    pub play9: String,
    /// リザルト画面スキンのパス。
    /// 空文字列なら bmz の固定描画を使用。
    /// `.json` / `.lr2skin` で終わるパスは beatoraja スキンとして扱う。
    #[serde(default)]
    pub result: String,
    /// コース最終リザルト画面スキンのパス。
    /// 空文字列なら bmz の固定描画を使用。
    /// `.json` / `.lr2skin` で終わるパスは beatoraja スキンとして扱う。
    #[serde(default)]
    pub course_result: String,
    /// 選曲スキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub select_offsets: Vec<SkinOffsetConfig>,
    /// 決定スキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decide_offsets: Vec<SkinOffsetConfig>,
    /// 4K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play4_offsets: Vec<SkinOffsetConfig>,
    /// 5K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play5_offsets: Vec<SkinOffsetConfig>,
    /// 6K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play6_offsets: Vec<SkinOffsetConfig>,
    /// 7K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play7_offsets: Vec<SkinOffsetConfig>,
    /// 8K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play8_offsets: Vec<SkinOffsetConfig>,
    /// 9K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play9_offsets: Vec<SkinOffsetConfig>,
    /// 10K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play10_offsets: Vec<SkinOffsetConfig>,
    /// 14K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play14_offsets: Vec<SkinOffsetConfig>,
    /// 24K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play24_offsets: Vec<SkinOffsetConfig>,
    /// 48K プレイスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub play48_offsets: Vec<SkinOffsetConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub battle5_offsets: Vec<SkinOffsetConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub battle7_offsets: Vec<SkinOffsetConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub battle24_offsets: Vec<SkinOffsetConfig>,
    /// リザルトスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_offsets: Vec<SkinOffsetConfig>,
    /// コースリザルトスキンのオフセット設定。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub course_result_offsets: Vec<SkinOffsetConfig>,
    /// v0.1.9 以前の全スロット共通オフセット。ロード時に各スロットへ移行する。
    #[serde(rename = "offsets", default, skip_serializing)]
    pub(crate) legacy_offsets: Vec<SkinOffsetConfig>,
    /// 選曲スキンのカスタマイズオプション選択 (オプション名 -> 選択肢名)。
    #[serde(default)]
    pub select_options: BTreeMap<String, String>,
    /// 決定スキンのカスタマイズオプション選択。
    #[serde(default)]
    pub decide_options: BTreeMap<String, String>,
    /// 5K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play5_options: BTreeMap<String, String>,
    /// 4K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play4_options: BTreeMap<String, String>,
    /// 6K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play6_options: BTreeMap<String, String>,
    /// 7K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play7_options: BTreeMap<String, String>,
    /// 8K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play8_options: BTreeMap<String, String>,
    /// 10K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play10_options: BTreeMap<String, String>,
    /// 14K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play14_options: BTreeMap<String, String>,
    /// 24K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play24_options: BTreeMap<String, String>,
    /// 48K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play48_options: BTreeMap<String, String>,
    #[serde(default)]
    pub battle5_options: BTreeMap<String, String>,
    #[serde(default)]
    pub battle7_options: BTreeMap<String, String>,
    #[serde(default)]
    pub battle24_options: BTreeMap<String, String>,
    /// 9K プレイスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub play9_options: BTreeMap<String, String>,
    /// リザルトスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub result_options: BTreeMap<String, String>,
    /// コースリザルトスキンのカスタマイズオプション選択。
    #[serde(default)]
    pub course_result_options: BTreeMap<String, String>,
    /// 選曲スキンのファイル選択 (filepath 定義名 -> 選択ファイルの相対パス)。
    #[serde(default)]
    pub select_files: BTreeMap<String, String>,
    /// 決定スキンのファイル選択。
    #[serde(default)]
    pub decide_files: BTreeMap<String, String>,
    /// 5K プレイスキンのファイル選択。
    #[serde(default)]
    pub play5_files: BTreeMap<String, String>,
    /// 4K プレイスキンのファイル選択。
    #[serde(default)]
    pub play4_files: BTreeMap<String, String>,
    /// 6K プレイスキンのファイル選択。
    #[serde(default)]
    pub play6_files: BTreeMap<String, String>,
    /// 7K プレイスキンのファイル選択。
    #[serde(default)]
    pub play7_files: BTreeMap<String, String>,
    /// 8K プレイスキンのファイル選択。
    #[serde(default)]
    pub play8_files: BTreeMap<String, String>,
    /// 10K プレイスキンのファイル選択。
    #[serde(default)]
    pub play10_files: BTreeMap<String, String>,
    /// 14K プレイスキンのファイル選択。
    #[serde(default)]
    pub play14_files: BTreeMap<String, String>,
    /// 24K プレイスキンのファイル選択。
    #[serde(default)]
    pub play24_files: BTreeMap<String, String>,
    /// 48K プレイスキンのファイル選択。
    #[serde(default)]
    pub play48_files: BTreeMap<String, String>,
    #[serde(default)]
    pub battle5_files: BTreeMap<String, String>,
    #[serde(default)]
    pub battle7_files: BTreeMap<String, String>,
    #[serde(default)]
    pub battle24_files: BTreeMap<String, String>,
    /// 9K プレイスキンのファイル選択。
    #[serde(default)]
    pub play9_files: BTreeMap<String, String>,
    /// リザルトスキンのファイル選択。
    #[serde(default)]
    pub result_files: BTreeMap<String, String>,
    /// コースリザルトスキンのファイル選択。
    #[serde(default)]
    pub course_result_files: BTreeMap<String, String>,
    /// 数値項目とノーツの拡縮基準。未設定のスロットはスキン側の定義に従う。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub numeric: BTreeMap<SkinSlot, SkinNumericConfig>,
    /// スキンスロットとファイル path ごとのカスタマイズ履歴。
    ///
    /// beatoraja の `skinHistory` 相当。スキンを切り替えても、各スキンの
    /// option / filepath / offset を前回値へ戻せるように保持する。
    #[serde(default)]
    pub history: BTreeMap<String, SkinHistoryEntryConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinAccessGrant {
    /// Canonical file selected by the user; a retargeted link needs reapproval.
    pub entry: String,
    pub roots: Vec<String>,
}

pub(crate) fn migrate_lr2_play_slot_offsets(
    paths: &AppPaths,
    access: &BTreeMap<String, SkinAccessGrant>,
    path: &str,
    offsets: &mut Vec<SkinOffsetConfig>,
) {
    let path = path.trim();
    if !crate::skin_loader::is_lr2_skin_path(std::path::Path::new(path)) {
        return;
    }

    const NOTES: &str = "Notes offset";
    let legacy_notes =
        |offset: &SkinOffsetConfig| offset.id == 31 && offset.name.as_deref() == Some(NOTES);
    let header = if offsets
        .iter()
        .any(|offset| (offset.id == 1 && offset.name.is_none()) || legacy_notes(offset))
    {
        paths
            .resolve_optional_path_ref(path)
            .ok()
            .flatten()
            .and_then(|entry| paths.skin_path_context_with_access(access, &entry).ok())
            .and_then(|context| bmz_skin::load_lr2_csv_skin_info_with_context(&context).ok())
    } else {
        None
    };

    // Without the header a named 31 may be a separate, user-defined
    // adjustment. Defer migration until we can resolve both bindings.
    if let Some(info) = &header
        && let Some(index) = offsets.iter().position(legacy_notes)
    {
        let keep_31 = info.declares_notes_offset_31;
        let current = offsets.iter().position(|o| {
            o.id == 30
                && (o.name.as_deref() == Some(NOTES)
                    || (o.name.is_none() && !info.custom_offset_30_only))
        });
        if let Some(current) = current {
            if keep_31 {
                // The settings UI shares the first saved value with the same name.
                offsets[current].name.get_or_insert_with(|| NOTES.into());
                let shared = SkinOffsetConfig { id: 31, ..offsets[current].clone() };
                if current > index && offsets[index] != shared {
                    // Move only 31, preserving the order of any distinct 30s.
                    offsets[index..=current].rotate_left(1);
                }
            }
        } else if !offsets.iter().any(|offset| offset.id == 30) {
            // A differently named ID 30 already drives this lane when saved.
            if !keep_31 {
                offsets[index].id = 30;
            } else if !info.custom_offset_30_only {
                offsets.insert(index, SkinOffsetConfig { id: 30, ..offsets[index].clone() });
            }
        }
        if !keep_31 {
            offsets.retain(|offset| !legacy_notes(offset));
        }
    }

    let migrate_unnamed = header.is_some_and(|info| info.has_legacy_all_offset);

    const NAME: &str = "All offset(%)";
    let has_named_legacy =
        offsets.iter().any(|offset| offset.id == 1 && offset.name.as_deref() == Some(NAME));
    let mut has_current = offsets
        .iter()
        .any(|offset| offset.id == 10 && matches!(offset.name.as_deref(), None | Some(NAME)));
    offsets.retain_mut(|offset| {
        let is_legacy_all_offset = offset.id == 1
            && (offset.name.as_deref() == Some(NAME) || (offset.name.is_none() && migrate_unnamed));
        if !is_legacy_all_offset {
            return true;
        }
        if has_current || (has_named_legacy && offset.name.is_none()) {
            return false;
        }
        offset.id = 10;
        offset.name = Some(NAME.to_string());
        has_current = true;
        true
    });
}

impl SkinConfig {
    pub fn numeric(&self, slot: SkinSlot) -> &SkinNumericConfig {
        static EMPTY: std::sync::LazyLock<SkinNumericConfig> =
            std::sync::LazyLock::new(SkinNumericConfig::default);
        self.numeric.get(&slot).unwrap_or(&EMPTY)
    }

    pub fn set_numeric(&mut self, slot: SkinSlot, values: SkinNumericConfig) {
        if values.is_default() {
            self.numeric.remove(&slot);
        } else {
            self.numeric.insert(slot, values);
        }
    }

    pub(crate) fn migrate_lr2_play_offsets(&mut self, paths: &AppPaths) {
        for (path, offsets) in [
            (&self.play4, &mut self.play4_offsets),
            (&self.play5, &mut self.play5_offsets),
            (&self.play6, &mut self.play6_offsets),
            (&self.play7, &mut self.play7_offsets),
            (&self.play8, &mut self.play8_offsets),
            (&self.play9, &mut self.play9_offsets),
            (&self.play10, &mut self.play10_offsets),
            (&self.play14, &mut self.play14_offsets),
            (&self.play24, &mut self.play24_offsets),
            (&self.play48, &mut self.play48_offsets),
            (&self.battle5, &mut self.battle5_offsets),
            (&self.battle7, &mut self.battle7_offsets),
            (&self.battle24, &mut self.battle24_offsets),
        ] {
            migrate_lr2_play_slot_offsets(paths, &self.external_access, path, offsets);
        }
    }

    /// Rename only the bundled antique offset; other skins may use the same old label.
    pub fn migrate_antique_bga_brightness(&mut self) {
        fn migrate(path: &str, offsets: &mut Vec<SkinOffsetConfig>) {
            if !path.replace('\\', "/").ends_with("mz-select/play/antique/system/play7main.luaskin")
            {
                return;
            }
            const OLD: &str = "BGAの明るさ(-255 ~ 0)";
            const NEW: &str = "前面BGAの明るさ(-255 ~ 0)";
            let has_new = offsets.iter().any(|offset| offset.name.as_deref() == Some(NEW));
            offsets.retain_mut(|offset| {
                if offset.name.as_deref() == Some(OLD) {
                    if has_new {
                        return false;
                    }
                    offset.name = Some(NEW.to_string());
                }
                true
            });
        }
        for (path, offsets) in [
            (&self.select, &mut self.select_offsets),
            (&self.decide, &mut self.decide_offsets),
            (&self.play4, &mut self.play4_offsets),
            (&self.play5, &mut self.play5_offsets),
            (&self.play6, &mut self.play6_offsets),
            (&self.play7, &mut self.play7_offsets),
            (&self.play8, &mut self.play8_offsets),
            (&self.play9, &mut self.play9_offsets),
            (&self.play10, &mut self.play10_offsets),
            (&self.play14, &mut self.play14_offsets),
            (&self.play24, &mut self.play24_offsets),
            (&self.play48, &mut self.play48_offsets),
            (&self.battle5, &mut self.battle5_offsets),
            (&self.battle7, &mut self.battle7_offsets),
            (&self.battle24, &mut self.battle24_offsets),
            (&self.result, &mut self.result_offsets),
            (&self.course_result, &mut self.course_result_offsets),
        ] {
            migrate(path, offsets);
        }
        for (key, entry) in &mut self.history {
            migrate(key, &mut entry.offsets);
        }
    }

    /// Preserve the first antique Ambient option when its UI label is shortened.
    pub fn migrate_legacy_ambient_option(&mut self) {
        fn migrate(options: &mut BTreeMap<String, String>) {
            if let Some(value) = options.remove("Ambientモード (BMZ)") {
                options.entry("Ambient".into()).or_insert(value);
            }
        }
        for options in [
            &mut self.select_options,
            &mut self.decide_options,
            &mut self.play4_options,
            &mut self.play5_options,
            &mut self.play6_options,
            &mut self.play7_options,
            &mut self.play8_options,
            &mut self.play9_options,
            &mut self.play10_options,
            &mut self.play14_options,
            &mut self.play24_options,
            &mut self.play48_options,
            &mut self.battle5_options,
            &mut self.battle7_options,
            &mut self.battle24_options,
            &mut self.result_options,
            &mut self.course_result_options,
        ] {
            migrate(options);
        }
        for entry in self.history.values_mut() {
            migrate(&mut entry.options);
        }
    }

    /// 旧形式の共通オフセットを、まだ個別設定がない全スロットへ引き継ぐ。
    pub fn migrate_legacy_offsets(&mut self) {
        let legacy_offsets = std::mem::take(&mut self.legacy_offsets);
        if legacy_offsets.is_empty() {
            return;
        }

        for offsets in [
            &mut self.select_offsets,
            &mut self.decide_offsets,
            &mut self.play4_offsets,
            &mut self.play5_offsets,
            &mut self.play6_offsets,
            &mut self.play7_offsets,
            &mut self.play8_offsets,
            &mut self.play9_offsets,
            &mut self.play10_offsets,
            &mut self.play14_offsets,
            &mut self.play24_offsets,
            &mut self.play48_offsets,
            &mut self.battle5_offsets,
            &mut self.battle7_offsets,
            &mut self.battle24_offsets,
            &mut self.result_offsets,
            &mut self.course_result_offsets,
        ] {
            if offsets.is_empty() {
                *offsets = legacy_offsets.clone();
            }
        }
    }

    pub(super) fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            external_access,
            select,
            decide,
            play5,
            play4,
            play6,
            play7,
            play8,
            play10,
            play14,
            play24,
            play48,
            battle5,
            battle7,
            battle24,
            play9,
            result,
            course_result,
            select_offsets,
            decide_offsets,
            play4_offsets,
            play5_offsets,
            play6_offsets,
            play7_offsets,
            play8_offsets,
            play9_offsets,
            play10_offsets,
            play14_offsets,
            play24_offsets,
            play48_offsets,
            battle5_offsets,
            battle7_offsets,
            battle24_offsets,
            result_offsets,
            course_result_offsets,
            legacy_offsets: _,
            select_options,
            decide_options,
            play5_options,
            play4_options,
            play6_options,
            play7_options,
            play8_options,
            play10_options,
            play14_options,
            play24_options,
            play48_options,
            battle5_options,
            battle7_options,
            battle24_options,
            play9_options,
            result_options,
            course_result_options,
            select_files,
            decide_files,
            play5_files,
            play4_files,
            play6_files,
            play7_files,
            play8_files,
            play10_files,
            play14_files,
            play24_files,
            play48_files,
            battle5_files,
            battle7_files,
            battle24_files,
            play9_files,
            result_files,
            course_result_files,
            numeric,
            history,
        } = self;
        *external_access == other.external_access
            && *select == other.select
            && *decide == other.decide
            && *play5 == other.play5
            && *play4 == other.play4
            && *play6 == other.play6
            && *play7 == other.play7
            && *play8 == other.play8
            && *play10 == other.play10
            && *play14 == other.play14
            && *play24 == other.play24
            && *play48 == other.play48
            && *battle5 == other.battle5
            && *battle7 == other.battle7
            && *battle24 == other.battle24
            && *play9 == other.play9
            && *result == other.result
            && *course_result == other.course_result
            && *select_offsets == other.select_offsets
            && *decide_offsets == other.decide_offsets
            && *play4_offsets == other.play4_offsets
            && *play5_offsets == other.play5_offsets
            && *play6_offsets == other.play6_offsets
            && *play7_offsets == other.play7_offsets
            && *play8_offsets == other.play8_offsets
            && *play9_offsets == other.play9_offsets
            && *play10_offsets == other.play10_offsets
            && *play14_offsets == other.play14_offsets
            && *play24_offsets == other.play24_offsets
            && *play48_offsets == other.play48_offsets
            && *battle5_offsets == other.battle5_offsets
            && *battle7_offsets == other.battle7_offsets
            && *battle24_offsets == other.battle24_offsets
            && *result_offsets == other.result_offsets
            && *course_result_offsets == other.course_result_offsets
            && *select_options == other.select_options
            && *decide_options == other.decide_options
            && *play5_options == other.play5_options
            && *play4_options == other.play4_options
            && *play6_options == other.play6_options
            && *play7_options == other.play7_options
            && *play8_options == other.play8_options
            && *play10_options == other.play10_options
            && *play14_options == other.play14_options
            && *play24_options == other.play24_options
            && *play48_options == other.play48_options
            && *battle5_options == other.battle5_options
            && *battle7_options == other.battle7_options
            && *battle24_options == other.battle24_options
            && *play9_options == other.play9_options
            && *result_options == other.result_options
            && *course_result_options == other.course_result_options
            && *select_files == other.select_files
            && *decide_files == other.decide_files
            && *play5_files == other.play5_files
            && *play4_files == other.play4_files
            && *play6_files == other.play6_files
            && *play7_files == other.play7_files
            && *play8_files == other.play8_files
            && *play10_files == other.play10_files
            && *play14_files == other.play14_files
            && *play24_files == other.play24_files
            && *play48_files == other.play48_files
            && *battle5_files == other.battle5_files
            && *battle7_files == other.battle7_files
            && *battle24_files == other.battle24_files
            && *play9_files == other.play9_files
            && *result_files == other.result_files
            && *course_result_files == other.course_result_files
            && *numeric == other.numeric
            && *history == other.history
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SkinHistoryEntryConfig {
    #[serde(default, skip_serializing_if = "SkinNumericConfig::is_default")]
    pub numeric: SkinNumericConfig,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub offsets: Vec<SkinOffsetConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SkinOffsetConfig {
    /// スキンが宣言した offset 名。
    ///
    /// beatoraja は設定値を ID ではなく名前で対応付ける。旧プロファイルには
    /// このフィールドが無いため、`None` の場合だけ ID を移行用 fallback とする。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub id: i32,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub w: i32,
    #[serde(default)]
    pub h: i32,
    #[serde(default)]
    pub r: i32,
    #[serde(default)]
    pub a: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IrConfig {
    #[serde(default)]
    pub primary_provider: String,
    /// 秘密情報 (refresh token / device key) の保存先。
    /// 開発時の Keychain 許可ダイアログを避けるため既定はファイル保存。
    #[serde(default)]
    pub credential_store: IrCredentialStoreConfig,
    #[serde(default)]
    pub providers: Vec<IrProviderConfig>,
    #[serde(default = "default_true")]
    pub prefetch_global_ranking_on_score_submit: bool,
    #[serde(default = "default_true")]
    pub prefetch_rival_ranking_on_score_submit: bool,
}

pub const BUILTIN_IR_PROVIDER_COUNT: usize = 3;

pub(super) fn default_true() -> bool {
    true
}

impl Default for IrConfig {
    fn default() -> Self {
        Self {
            primary_provider: String::new(),
            credential_store: IrCredentialStoreConfig::default(),
            providers: vec![
                IrProviderConfig::bmz_ir(),
                IrProviderConfig::rian_ir(),
                IrProviderConfig::bms_ir(),
            ],
            prefetch_global_ranking_on_score_submit: true,
            prefetch_rival_ranking_on_score_submit: true,
        }
    }
}

impl IrConfig {
    /// 組み込み枠を先頭へ集め、既存のカスタムproviderを後続へ保つ。
    pub fn normalize_builtin_providers(&mut self) -> bool {
        use crate::ir::provider_key::is_retired_provider;

        let previous = self.providers.clone();
        let mut remaining = std::mem::take(&mut self.providers);
        remaining
            .retain(|p| !is_retired_provider(&p.provider) && !is_retired_provider(&p.provider_key));
        let retired_primary = is_retired_provider(&self.primary_provider);
        if retired_primary {
            self.primary_provider.clear();
        }

        let mut bmz = take_matching_provider(&mut remaining, is_bmz_ir_builtin)
            .unwrap_or_else(IrProviderConfig::bmz_ir);
        bmz.provider = crate::ir::bmz_official::BMZ_IR_PROVIDER.to_string();
        bmz.base_url = crate::ir::bmz_official::BMZ_IR_DEFAULT_BASE_URL.to_string();

        let mut rian = take_matching_provider(&mut remaining, is_rian_ir_builtin)
            .unwrap_or_else(IrProviderConfig::rian_ir);
        rian.provider = crate::ir::rian_ir::RIAN_IR_PROVIDER.to_string();
        rian.base_url = crate::ir::rian_ir::RIAN_IR_PUBLIC_BASE_URL.to_string();

        let mut bms_ir = take_matching_provider(&mut remaining, is_bms_ir_builtin)
            .unwrap_or_else(IrProviderConfig::bms_ir);
        bms_ir.provider = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
        bms_ir.base_url = crate::ir::bms_ir::BMS_IR_DEFAULT_BASE_URL.to_string();

        self.providers = Vec::with_capacity(remaining.len() + BUILTIN_IR_PROVIDER_COUNT);
        self.providers.push(bmz);
        self.providers.push(rian);
        self.providers.push(bms_ir);
        self.providers.extend(remaining);
        retired_primary || self.providers != previous
    }
}

/// IR 秘密情報の保存先。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum IrCredentialStoreConfig {
    /// プロファイル配下の JSON ファイル (unix では 0600)。
    #[default]
    File,
    /// OS credential store (Keychain / Credential Manager / Secret Service)。
    Os,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IrProviderConfig {
    pub provider: String,
    /// IR サーバーが返す provider key。credentials / device key / queued job の識別に使う。
    #[serde(default)]
    pub provider_key: String,
    /// IR サーバーの base URL (例: `https://ir.example.com`)。
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub account_display_name: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub send_policy: IrSendPolicyConfig,
    #[serde(default)]
    pub role: IrProviderRoleConfig,
    #[serde(default)]
    pub last_login_at: Option<i64>,
    #[serde(default)]
    pub last_success_at: Option<i64>,
}

impl IrProviderConfig {
    pub fn bmz_ir() -> Self {
        Self::new(
            crate::ir::bmz_official::BMZ_IR_PROVIDER,
            crate::ir::bmz_official::BMZ_IR_DEFAULT_BASE_URL,
        )
    }

    pub fn rian_ir() -> Self {
        Self::new(crate::ir::rian_ir::RIAN_IR_PROVIDER, crate::ir::rian_ir::RIAN_IR_PUBLIC_BASE_URL)
    }

    pub fn bms_ir() -> Self {
        Self::new(crate::ir::bms_ir::BMS_IR_PROVIDER, crate::ir::bms_ir::BMS_IR_DEFAULT_BASE_URL)
    }

    pub fn custom() -> Self {
        Self::new(crate::ir::bmz_official::BMZ_IR_PROVIDER, "")
    }

    fn new(provider: &str, base_url: &str) -> Self {
        Self {
            provider: provider.to_string(),
            provider_key: String::new(),
            base_url: base_url.to_string(),
            enabled: false,
            account_display_name: String::new(),
            account_id: String::new(),
            send_policy: IrSendPolicyConfig::default(),
            role: IrProviderRoleConfig::default(),
            last_login_at: None,
            last_success_at: None,
        }
    }
}

fn take_matching_provider(
    providers: &mut Vec<IrProviderConfig>,
    predicate: impl Fn(&IrProviderConfig) -> bool,
) -> Option<IrProviderConfig> {
    let best_priority = providers
        .iter()
        .filter(|provider| predicate(provider))
        .map(provider_migration_priority)
        .max()?;
    let index = providers.iter().position(|provider| {
        predicate(provider) && provider_migration_priority(provider) == best_priority
    })?;
    Some(providers.remove(index))
}

fn provider_migration_priority(provider: &IrProviderConfig) -> (bool, bool, i64) {
    (
        !provider.provider_key.trim().is_empty(),
        provider.enabled,
        provider.last_login_at.unwrap_or(i64::MIN),
    )
}

fn is_bmz_ir_builtin(provider: &IrProviderConfig) -> bool {
    !crate::ir::rian_ir::is_rian_ir_config(provider)
        && !crate::ir::bms_ir::is_bms_ir_config(provider)
        && normalized_ir_base_url(&provider.base_url)
            == normalized_ir_base_url(crate::ir::bmz_official::BMZ_IR_DEFAULT_BASE_URL)
}

fn is_bms_ir_builtin(provider: &IrProviderConfig) -> bool {
    crate::ir::bms_ir::is_bms_ir_config(provider)
        || normalized_ir_base_url(&provider.base_url)
            == normalized_ir_base_url(crate::ir::bms_ir::BMS_IR_DEFAULT_BASE_URL)
}

fn is_rian_ir_builtin(provider: &IrProviderConfig) -> bool {
    crate::ir::rian_ir::is_rian_ir_config(provider)
        && [
            crate::ir::rian_ir::RIAN_IR_PUBLIC_BASE_URL,
            crate::ir::rian_ir::RIAN_IR_DEFAULT_BASE_URL,
        ]
        .into_iter()
        .any(|url| normalized_ir_base_url(&provider.base_url) == normalized_ir_base_url(url))
}

pub fn normalized_ir_base_url(url: &str) -> Option<String> {
    let mut parsed = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    parsed.set_fragment(None);
    parsed.set_query(None);
    let path = parsed.path().trim_end_matches('/').to_string();
    parsed.set_path(if path.is_empty() { "/" } else { &path });
    Some(parsed.to_string().trim_end_matches('/').to_ascii_lowercase())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IrSendPolicyConfig {
    UpdateScore,
    #[default]
    Always,
    CompleteSong,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IrProviderRoleConfig {
    #[default]
    SubmitOnly,
    Primary,
}

impl ProfileConfig {
    pub fn new_default(id: &str, display_name: &str, now: i64) -> Self {
        Self {
            version: PROFILE_CONFIG_VERSION,
            id: id.to_string(),
            display_name: display_name.to_string(),
            created_at: now,
            updated_at: now,
            play: PlayDefaultsConfig {
                rule_mode: RuleMode::Beatoraja,
                additional_rules: Vec::new(),
                ln_mode_policy: LnPolicySetting::AutoLn,
                key_mode_conversion: KeyModeConversionConfig::Off,
                double_mirror_auto_scratch: false,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                seven_to_six: false,
                gauge: GaugeTypeConfig::Normal,
                gauge_auto_shift: GaugeAutoShiftConfig::Off,
                bottom_shiftable_gauge: BottomShiftableGaugeConfig::AssistEasy,
                random: RandomOptionConfig::Off,
                random2: RandomOptionConfig::Off,
                s_random_correction: SRandomCorrectionConfig::default(),
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
                double_option: DoubleOptionConfig::Off,
                hs_fix: HsFixConfig::Off,
                target: TargetOptionConfig::None,
                lane_effect: LaneEffectConfig::Off,
                assist: AssistOptionConfig::default(),
                guide_se: false,
                note_retention: false,
                session_mode: Some(SessionMode::Normal),
                auto_play: false,
                bga: default_bga_mode(),
                bga_expand: default_bga_expand(),
                ghost_display: 0,
                misslayer_duration_ms: default_misslayer_duration_ms(),
                wait_all_notes_result: false,
                hide_misslayer_on_good: false,
                play_keysound_on_miss: false,
                assist_easy_equal_damage: false,
                play_exit_hold_ms: default_play_exit_hold_ms(),
                show_ln_tail_cap: false,
                playback_seek_controls: false,
                pre_start_e3_quick_retry: false,
                show_hidden_notes: false,
                show_replay_inputs: false,
                hide_auto_scratch_notes: false,
            },
            judge: JudgeConfig {
                input_offset_us: 0,
                visual_offset_us: 0,
                visual_offset_auto_adjust: false,
                auto_adjust_target: AutoAdjustTarget::Visual,
                judge_algorithm: JudgeAlgorithmConfig::Combo,
                fast_slow_display_threshold_ms: 0,
                fast_slow_display_scope: FastSlowDisplayScope::Auto,
            },
            lane: LaneViewConfig {
                hispeed_transition_ms: default_hispeed_transition_ms(),
                hispeed: 2.0,
                base_hispeed: default_base_hispeed(),
                floating_policy: default_floating_policy(),
                normal_hispeed_level: default_normal_hispeed_level(),
                classic_hispeed_step: default_classic_hispeed_step(),
                floating_hispeed_step: default_floating_hispeed_step(),
                hispeed_change_type: HispeedChangeTypeConfig::Fixed,
                hispeed_change_ratio: default_hispeed_change_ratio(),
                sudden: DEFAULT_LANE_COVER_AMOUNT,
                lift: DEFAULT_LANE_COVER_AMOUNT,
                lift_enabled: false,
                hispeed_auto_adjust: true,
                hidden: DEFAULT_LANE_COVER_AMOUNT,
                target_green_number: 300,
                constant_enabled: false,
                constant_fade_ms: default_constant_fade_ms(),
            },
            play_mode: BTreeMap::new(),
            source_options: BTreeMap::new(),
            active_source_mode: bmz_core::key_mode::SourceKeyMode::K7,
            active_play_mode: bmz_core::key_mode::InputKeyMode::K7,
            disk_revision: Default::default(),
            cli_play: None,
            input: crate::config::play_input::default_profile_input(),
            rival: RivalConfig {
                active_rival: String::new(),
                chart_replication_mode: ChartReplicationModeConfig::default(),
                entries: Vec::new(),
            },
            replay: ReplayConfig { auto_save: true, slot_rules: default_slot_rules() },
            ir: IrConfig::default(),
            ui: UiConfig {
                language: AppLocale::system_default().code().to_owned(),
                theme: "default".to_string(),
                scale_percent: 100,
                show_fps: false,
                mouse_cursor_mode: MouseCursorMode::default(),
                confirm_on_exit: false,
            },
            audio_mix: AudioMixConfig {
                mixer: Default::default(),
                normalize_chart_volume: true,
                normalize_system_bgm_volume: true,
                master_volume: 50,
                key_volume: 50,
                auto_keysound: false,
                auto_keysound_fallback: false,
                auto_keysound_mine: true,
                bgm_volume: 50,
                preview_volume: 50,
                song_preview_mode: SongPreviewMode::default(),
                system_bgm_volume: default_system_bgm_volume(),
                system_se_volume: default_system_se_volume(),
            },
            system_sound: SystemSoundConfig::default(),
            skin: SkinConfig::default(),
            select: SelectStateConfig::default(),
            statistics: StatisticsConfig::default(),
        }
    }
}
