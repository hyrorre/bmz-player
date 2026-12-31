//! The options planned for an arena play against what the chart loader applies, over the
//! combinations of the settings.

use super::arena_options::{ArrangeValues, applied_extras, configured_extras, planned_arrange};
use super::*;
use crate::config::profile_config::{
    AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode,
    SRandomCorrectionConfig,
};
use crate::ln_policy::LnPolicySetting;
use crate::select_options::ArrangeOption::{self, *};
use bmz_arena_proto::{KeyConversion, PlayExtras, assist};

const ARRANGES: [ArrangeOption; 12] = [
    Normal, Mirror, Random, RRandom, SRandom, Spiral, HRandom, AllScratch, RandomEx, SRandomEx,
    FRandom, MFRandom,
];

/// A chart of the given channels with a few notes on each.
fn chart_text(channels: &[u32]) -> String {
    let mut text = String::from("#BPM 120\n#WAV01 a.wav\n");
    for (measure, channel) in (1..).zip(channels) {
        text.push_str(&format!("#{measure:03}{channel}:0101\n"));
    }
    text
}

struct Loaded {
    _dir: tempfile::TempDir,
    library: LibraryDatabase,
    chart_id: i64,
    source: SourceKeyMode,
}

fn load(name: &str, text: &str) -> Loaded {
    use crate::storage::import::import_chart_file;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
    run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
    let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
    let chart = library.list_charts_by_ids(&[chart_id]).unwrap().remove(0);
    let source = chart.source_key_mode().unwrap();
    Loaded { _dir: dir, library, chart_id, source }
}

/// Whether the loaded chart has two sides, as the app reads it.
fn loaded_double(loaded: &TransformedPlayChart) -> bool {
    loaded.chart.metadata.key_modes.arrangement_layout().raw().is_double()
}

fn check(chart: &Loaded, options: &PlaySessionOptions) {
    let planned = planned_arrange(chart.source, true, options);
    let loaded = load_transformed_chart_for_play(&chart.library, chart.chart_id, options)
        .unwrap_or_else(|error| panic!("{error:#}"));
    let applied = ArrangeValues::applied(&loaded.applied_arrange, loaded_double(&loaded));
    let text = |values: ArrangeValues| {
        values.play_options(
            options.chart_rule(),
            LnPolicySetting::AutoLn,
            false,
            PlayExtras::default(),
        )
    };
    let planned_extras =
        configured_extras(options.assist, options.freq_semitones, planned.key_mode_conversion);
    let applied_extras = applied_extras(
        loaded.assist_runtime,
        loaded.applied_arrange.auto_scratch_applied,
        options.chart_rule(),
        loaded.applied_arrange.freq_semitones,
        applied.key_mode_conversion,
    );
    assert_eq!(
        (planned_extras.freq, planned_extras.key_mode_conversion),
        (applied_extras.freq, applied_extras.key_mode_conversion),
        "conversion {:?} rule {:?}",
        options.key_mode_conversion,
        options.chart_rule(),
    );
    assert_eq!(applied_extras.assists & !planned_extras.assists, 0, "{:?}", options.assist);
    assert_eq!(
        text(planned),
        text(applied),
        "source {:?} rule {:?} arrange {:?}/{:?} double {:?} conversion {:?} scheme {:?}",
        chart.source,
        options.chart_rule(),
        options.arrange,
        options.arrange_2p,
        options.double_option,
        options.key_mode_conversion,
        options.s_random_scheme,
    );
}

/// Every assist that changes the notes or the judge, to see that the loader keeps within it.
fn every_assist() -> AssistOptionConfig {
    AssistOptionConfig {
        expand_judge: true,
        key_pgreat_rate: 200,
        scroll_mode: AssistScrollMode::Remove,
        long_note_mode: AssistLongNoteMode::AddAll,
        mine_mode: AssistMineMode::Remove,
        bpm_guide: true,
        extra_note_depth: 1,
        auto_scratch: true,
        ..Default::default()
    }
}

fn options(rule: RuleMode, scheme: SRandomScheme) -> PlaySessionOptions {
    PlaySessionOptions {
        rule_mode: rule,
        s_random_scheme: scheme,
        freq_semitones: 2,
        assist: every_assist(),
        lr2_placement: Lr2PlacementMode::Auto,
        bms_random_seed: Some(1234),
        arrange_seed: Some(77),
        arrange_seed_2p: Some(78),
        ..Default::default()
    }
}

fn rules_and_schemes() -> Vec<(RuleMode, SRandomScheme)> {
    let mut all = Vec::new();
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
        for correction in [
            SRandomCorrectionConfig::Lr2,
            SRandomCorrectionConfig::Beatoraja,
            SRandomCorrectionConfig::Lm120Hz,
        ] {
            all.push((rule, SRandomScheme::from_correction(correction)));
        }
    }
    all
}

const SP7: &[u32] = &[11, 12, 13, 14, 15, 18, 19, 16];
const DP14: &[u32] = &[11, 12, 13, 14, 15, 18, 19, 16, 21, 22, 23, 24, 25, 28, 29, 26];

#[test]
fn planned_options_of_a_single_play_chart_match_the_loader() {
    let chart = load("sp.bms", &chart_text(SP7));
    for (rule, scheme) in rules_and_schemes() {
        for arrange in ARRANGES {
            for arrange_2p in [Normal, Random, SRandom, HRandom, RandomEx] {
                let mut options = options(rule, scheme);
                options.arrange = arrange;
                options.arrange_2p = arrange_2p;
                check(&chart, &options);
            }
        }
    }
}

#[test]
fn planned_options_of_a_double_play_chart_match_the_loader() {
    let chart = load("dp.bms", &chart_text(DP14));
    for (rule, scheme) in rules_and_schemes() {
        for double in [DoubleOption::Off, DoubleOption::Flip] {
            for arrange in ARRANGES {
                for arrange_2p in ARRANGES {
                    let mut options = options(rule, scheme);
                    options.double_option = double;
                    options.arrange = arrange;
                    options.arrange_2p = arrange_2p;
                    check(&chart, &options);
                }
            }
        }
    }
}

#[test]
fn planned_options_with_battle_and_key_mode_conversions_match_the_loader() {
    let sp = load("sp.bms", &chart_text(SP7));
    let nine = load("nine.pms", &chart_text(&[11, 12, 13, 14, 15, 22, 23, 24, 25]));
    for (rule, scheme) in rules_and_schemes() {
        for arrange in ARRANGES {
            for arrange_2p in [Normal, Mirror, SRandom] {
                for double in [DoubleOption::Battle, DoubleOption::BattleAutoScratch] {
                    let mut options = options(rule, scheme);
                    options.double_option = double;
                    options.arrange = arrange;
                    options.arrange_2p = arrange_2p;
                    check(&sp, &options);
                }
                for conversion in [
                    KeyModeConversionConfig::SpToDp,
                    KeyModeConversionConfig::SevenToNine,
                    KeyModeConversionConfig::SevenToSix,
                    KeyModeConversionConfig::SevenToEight,
                ] {
                    let mut options = options(rule, scheme);
                    options.key_mode_conversion = conversion;
                    options.arrange = arrange;
                    options.arrange_2p = arrange_2p;
                    check(&sp, &options);
                }
            }
            for arrange_2p in [Normal, Mirror, Random, SRandom] {
                let mut options = options(rule, scheme);
                options.arrange = arrange;
                options.arrange_2p = arrange_2p;
                check(&nine, &options);
            }
        }
    }
}

/// The extras the loader applies to the chart for `options`.
fn loaded_extras(chart: &Loaded, options: &PlaySessionOptions) -> PlayExtras {
    let loaded = load_transformed_chart_for_play(&chart.library, chart.chart_id, options)
        .unwrap_or_else(|error| panic!("{error:#}"));
    let applied = ArrangeValues::applied(&loaded.applied_arrange, loaded_double(&loaded));
    applied_extras(
        loaded.assist_runtime,
        loaded.applied_arrange.auto_scratch_applied,
        options.chart_rule(),
        loaded.applied_arrange.freq_semitones,
        applied.key_mode_conversion,
    )
}

/// The assists applied to a chart of `channels` with only `set` configured.
fn applied_assists(
    channels: &[u32],
    rule: RuleMode,
    set: impl Fn(&mut AssistOptionConfig),
) -> (u32, u32) {
    let chart = load("sp.bms", &chart_text(channels));
    let mut options = options(rule, SRandomScheme::from_correction(Default::default()));
    options.assist = AssistOptionConfig::default();
    set(&mut options.assist);
    let configured = configured_extras(options.assist, 0, KeyConversion::Off);
    (configured.assists, loaded_extras(&chart, &options).assists)
}

#[test]
fn an_assist_without_an_effect_on_the_chart_is_not_applied() {
    let no_scratch: &[u32] = &[11, 12, 13];
    let auto = |a: &mut AssistOptionConfig| a.auto_scratch = true;
    assert_eq!(applied_assists(no_scratch, RuleMode::Beatoraja, auto), (assist::AUTO_SCRATCH, 0));
    assert_eq!(
        applied_assists(SP7, RuleMode::Beatoraja, auto),
        (assist::AUTO_SCRATCH, assist::AUTO_SCRATCH)
    );
    // No BGM, no mine and a constant BPM.
    let extra = |a: &mut AssistOptionConfig| a.extra_note_depth = 2;
    assert_eq!(applied_assists(SP7, RuleMode::Beatoraja, extra), (assist::EXTRA_NOTE, 0));
    let mine = |a: &mut AssistOptionConfig| a.mine_mode = AssistMineMode::Remove;
    assert_eq!(applied_assists(SP7, RuleMode::Beatoraja, mine), (assist::MINE_REMOVE, 0));
    let guide = |a: &mut AssistOptionConfig| a.bpm_guide = true;
    assert_eq!(applied_assists(SP7, RuleMode::Beatoraja, guide), (assist::BPM_GUIDE, 0));
}

#[test]
fn expand_judge_is_not_applied_in_dx() {
    let expand = |a: &mut AssistOptionConfig| {
        a.expand_judge = true;
        a.key_pgreat_rate = 200;
    };
    let bit = assist::EXPAND_JUDGE;
    assert_eq!(applied_assists(SP7, RuleMode::Dx, expand), (bit, 0));
    assert_eq!(applied_assists(SP7, RuleMode::Beatoraja, expand), (bit, bit));
}

#[test]
fn the_extras_of_the_settings_and_of_a_play() {
    let bits = |config| configured_extras(config, 3, KeyConversion::SpToDp);
    let display_only =
        AssistOptionConfig { judge_area: true, mark_note: true, ..Default::default() };
    assert_eq!(
        bits(display_only),
        PlayExtras { freq: 3, assists: 0, key_mode_conversion: KeyConversion::SpToDp }
    );
    let long =
        |long_note_mode| bits(AssistOptionConfig { long_note_mode, ..Default::default() }).assists;
    assert_eq!(long(AssistLongNoteMode::Remove), assist::LONGNOTE_REMOVE);
    for mode in [AssistLongNoteMode::AddCn, AssistLongNoteMode::AddHcn, AssistLongNoteMode::AddAll]
    {
        assert_eq!(long(mode), assist::LONGNOTE_ADD);
    }
    assert_eq!(long(AssistLongNoteMode::AddLn), 0);
    let scroll = AssistOptionConfig { scroll_mode: AssistScrollMode::Add, ..Default::default() };
    assert_eq!(bits(scroll).assists, 0);
    assert_eq!(bits(every_assist()).assists, {
        use assist::*;
        EXPAND_JUDGE
            | SCROLL_REMOVE
            | BPM_GUIDE
            | MINE_REMOVE
            | EXTRA_NOTE
            | AUTO_SCRATCH
            | LONGNOTE_ADD
    });

    let runtime = |effective_mask, long_note_mode| bmz_gameplay::session::AssistRuntime {
        effective_mask,
        long_note_mode: long_note_mode as i64,
        ..Default::default()
    };
    let applied = |runtime, auto| {
        applied_extras(runtime, auto, RuleMode::Beatoraja, 0, KeyConversion::Off).assists
    };
    // JUDGE AREA and MARK NOTE have mask bits too, which are not sent.
    let display = crate::assist::JUDGE_AREA_MASK | crate::assist::MARK_NOTE_MASK;
    assert_eq!(applied(runtime(display, AssistLongNoteMode::Off), false), 0);
    let legacy = crate::assist::LEGACY_NOTE_MASK;
    let removed = applied(runtime(legacy, AssistLongNoteMode::Remove), false);
    assert_eq!(removed, assist::LONGNOTE_REMOVE);
    let added = applied(runtime(legacy, AssistLongNoteMode::AddCn), true);
    assert_eq!(added, assist::LONGNOTE_ADD | assist::AUTO_SCRATCH);
}

/// The library lists this as 7 keys and LR2 reads it as 5 (`18` is in an unselected branch), so
/// the planned conversion is not applied. This is why the room does not compare it.
#[test]
fn a_chart_lr2_reads_with_other_keys_is_not_converted_as_planned() {
    let text = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00118:01\n#ENDIF\n#ENDRANDOM\n\
        #00211:01\n#00312:01\n#00413:01\n#00514:01\n#00615:01\n";
    let chart = load("listed.bms", text);
    let mut options = options(RuleMode::Lr2, SRandomScheme::from_correction(Default::default()));
    options.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    options.bms_random_seed = Some(1);
    let planned = planned_arrange(chart.source, true, &options);
    assert_eq!(planned.key_mode_conversion, KeyConversion::SevenToNine);
    assert_eq!(loaded_extras(&chart, &options).key_mode_conversion, KeyConversion::Off);
}

/// The library lists this as 14 keys and LR2 reads it as 7 (the 2P notes are only in an
/// unselected branch), so the planned DOUBLE option and 2P ARRANGE are not applied. This is why
/// the room lets them be dropped.
#[test]
fn a_chart_lr2_reads_as_single_drops_the_settings_of_the_second_side() {
    let text = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00121:01\n#00128:01\n#ENDIF\n\
        #ENDRANDOM\n#00211:01\n#00312:01\n#00413:01\n#00514:01\n#00615:01\n#00718:01\n";
    let chart = load("listed.bms", text);
    let mut options = options(RuleMode::Lr2, SRandomScheme::from_correction(Default::default()));
    options.double_option = DoubleOption::Flip;
    options.arrange_2p = Random;
    options.bms_random_seed = Some(1);
    let planned = planned_arrange(chart.source, true, &options);
    assert_eq!((planned.double_option, planned.arrange_2p), (DoubleOption::Flip, Random));
    let loaded = load_transformed_chart_for_play(&chart.library, chart.chart_id, &options)
        .unwrap_or_else(|error| panic!("{error:#}"));
    let applied = ArrangeValues::applied(&loaded.applied_arrange, loaded_double(&loaded));
    assert_eq!((applied.double_option, applied.arrange_2p), (DoubleOption::Off, Normal));
}
