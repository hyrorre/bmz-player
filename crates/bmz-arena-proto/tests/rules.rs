//! Room rules: the JSON form and the check of options against them.

use bmz_arena_proto::*;
use serde_json::json;

fn options(arrange: &str, rule: &str, ln: &str, algo: Option<&str>, constant: bool) -> PlayOptions {
    PlayOptions {
        arrange: arrange.into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        rule_mode: rule.into(),
        ln_mode: ln.into(),
        srandom_algorithm: algo.map(str::to_string),
        constant,
        extras: Default::default(),
        sides: 1,
    }
}

fn with(f: impl FnOnce(&mut RuleOptions)) -> RoomRules {
    let mut rules = RoomRules::default();
    f(&mut rules.options);
    rules
}

#[test]
fn rules_json_matches_the_design_example() {
    let text = r#"{"rules_revision":3,"options":{"constant":{"fixed":false}},"require_same_layout":false}"#;
    let rules: RoomRules = serde_json::from_str(text).expect("design example");
    assert_eq!(rules.rules_revision, 3);
    assert_eq!(rules.options.constant, Some(ConstantRule::Off));
    assert_eq!(rules.options.arrange, None);
    let again = serde_json::to_value(&rules).expect("value");
    assert_eq!(again, serde_json::from_str::<serde_json::Value>(text).expect("json"));
}

#[test]
fn restrictions_use_the_documented_json() {
    let rules = with(|o| {
        o.arrange = Some(Restriction::Allowed(vec!["off".into(), "mirror".into()]));
        o.rule_mode = Some(Restriction::Fixed("dx".into()));
    });
    let value = serde_json::to_value(&rules).expect("value");
    assert_eq!(value["options"]["arrange"], json!({"allowed": ["off", "mirror"]}));
    assert_eq!(value["options"]["rule_mode"], json!({"fixed": "dx"}));
}

#[test]
fn constant_rule_rejects_fixed_true() {
    let result = serde_json::from_str::<RuleOptions>(r#"{"constant":{"fixed":true}}"#);
    assert!(result.is_err());
}

#[test]
fn default_rules_accept_any_options() {
    let rules = RoomRules::default();
    assert_eq!(rules.rules_revision, 1);
    assert!(!rules.require_same_layout);
    let a = options("random", "beatoraja", "auto", Some("normal"), true);
    let b = options("mirror", "dx", "force_cn", None, false);
    assert_eq!(rules.check(&a), Ok(()));
    assert_eq!(rules.check(&b), Ok(()));
}

#[test]
fn fixed_and_allowed_are_checked_per_item() {
    let good = options("off", "dx", "auto", Some("normal"), false);
    let cases: [(RuleItem, RuleOptions, PlayOptions); 5] = [
        (
            RuleItem::Arrange,
            RuleOptions { arrange: Some(Restriction::Fixed("off".into())), ..Default::default() },
            PlayOptions { arrange: "random".into(), ..good.clone() },
        ),
        (
            RuleItem::RuleMode,
            RuleOptions {
                rule_mode: Some(Restriction::Allowed(vec!["dx".into(), "beatoraja".into()])),
                ..Default::default()
            },
            PlayOptions { rule_mode: "lr2".into(), ..good.clone() },
        ),
        (
            RuleItem::LnMode,
            RuleOptions { ln_mode: Some(Restriction::Fixed("auto".into())), ..Default::default() },
            PlayOptions { ln_mode: "force_cn".into(), ..good.clone() },
        ),
        (
            RuleItem::SrandomAlgorithm,
            RuleOptions {
                srandom_algorithm: Some(Restriction::Fixed("normal".into())),
                ..Default::default()
            },
            PlayOptions { srandom_algorithm: Some("fast".into()), ..good.clone() },
        ),
        (
            RuleItem::Constant,
            RuleOptions { constant: Some(ConstantRule::Off), ..Default::default() },
            PlayOptions { constant: true, ..good.clone() },
        ),
    ];
    for (item, restriction, bad) in cases {
        let rules = RoomRules { options: restriction, ..RoomRules::default() };
        assert_eq!(rules.check(&good), Ok(()), "{item:?} accepts the good options");
        let violation = rules.check(&bad).expect_err("the bad options are refused");
        assert_eq!(violation.item, item);
    }
}

#[test]
fn comparison_ignores_ascii_case() {
    let rules = with(|o| o.rule_mode = Some(Restriction::Fixed("DX".into())));
    assert_eq!(rules.check(&options("off", "dx", "auto", None, false)), Ok(()));
    assert_eq!(rules.check(&options("off", "Dx", "auto", None, false)), Ok(()));
}

#[test]
fn arrange_restriction_also_covers_the_2p_side_when_present() {
    let rules = with(|o| o.arrange = Some(Restriction::Fixed("off".into())));
    let mut dp = options("off", "dx", "auto", None, false);
    assert_eq!(rules.check(&dp), Ok(()));
    dp.arrange_2p = "random".into();
    assert_eq!(rules.check(&dp).expect_err("2p").item, RuleItem::Arrange);
    dp.arrange_2p = "off".into();
    dp.double_option = "flip".into();
    assert_eq!(rules.check(&dp), Ok(()), "FLIP is not restricted");
}

#[test]
fn srandom_algorithm_only_applies_to_srandom_users() {
    let rules = with(|o| o.srandom_algorithm = Some(Restriction::Fixed("normal".into())));
    assert_eq!(rules.check(&options("mirror", "dx", "auto", None, false)), Ok(()));
    assert!(rules.check(&options("s-random", "dx", "auto", Some("fast"), false)).is_err());
}

#[test]
fn constant_free_room_accepts_both() {
    let rules = RoomRules::default();
    assert_eq!(rules.check(&options("off", "dx", "auto", None, true)), Ok(()));
    assert_eq!(rules.check(&options("off", "dx", "auto", None, false)), Ok(()));
}

/// The S-RANDOM correction also applies to S-RANDOM EX, so a room that fixes the algorithm
/// requires an id for it too.
#[test]
fn s_random_ex_uses_srandom_as_well() {
    let mut options = PlayOptions { arrange: "s-random-ex".into(), ..Default::default() };
    assert!(options.uses_srandom());
    options.arrange = "S-RANDOM-EX".into();
    assert!(options.uses_srandom());
    options.arrange = "off".into();
    options.arrange_2p = "s-random-ex".into();
    assert!(options.uses_srandom());
    let rules = RoomRules {
        options: RuleOptions {
            srandom_algorithm: Some(Restriction::Fixed("x".into())),
            ..RuleOptions::default()
        },
        ..RoomRules::default()
    };
    let ex = PlayOptions { arrange: "s-random-ex".into(), ..Default::default() };
    assert!(rules.check(&ex).is_err());
}

#[test]
fn uses_srandom_follows_the_arrangement_spelling() {
    let mut options = PlayOptions { arrange: "s-random".into(), ..Default::default() };
    assert!(options.uses_srandom());
    options.arrange = " S-Random ".into();
    assert!(options.uses_srandom());
    options.arrange = "random".into();
    assert!(!options.uses_srandom());
    options.arrange_2p = "s-random".into();
    assert!(options.uses_srandom());
}

#[test]
fn a_room_with_an_srandom_algorithm_requires_one_when_srandom_is_used() {
    let rules = RoomRules {
        options: RuleOptions {
            srandom_algorithm: Some(Restriction::Fixed("x".into())),
            ..Default::default()
        },
        ..Default::default()
    };
    let srandom = PlayOptions {
        arrange: "s-random".into(),
        rule_mode: "beatoraja".into(),
        ln_mode: "auto".into(),
        ..Default::default()
    };
    assert_eq!(
        rules.check(&srandom).expect_err("missing algorithm").item,
        RuleItem::SrandomAlgorithm
    );
    let with = PlayOptions { srandom_algorithm: Some("x".into()), ..srandom.clone() };
    assert!(rules.check(&with).is_ok());
    let other = PlayOptions { arrange: "random".into(), ..srandom };
    assert!(rules.check(&other).is_ok(), "without S-RANDOM no algorithm is needed");
}

/// Review 5, point 6: the CONSTANT rule writes the JSON it has always written.
#[test]
fn g6_the_constant_rule_writes_the_same_json_as_before() {
    let options = RuleOptions { constant: Some(ConstantRule::Off), ..Default::default() };
    assert_eq!(
        serde_json::to_value(&options).expect("value"),
        json!({"constant": {"fixed": false}})
    );
}

/// Review 5, point 6: what is written is read back as the same value, and ON is still refused.
#[test]
fn g6_a_constant_rule_round_trips() {
    let options = RuleOptions { constant: Some(ConstantRule::Off), ..Default::default() };
    let text = serde_json::to_string(&options).expect("text");
    assert_eq!(serde_json::from_str::<RuleOptions>(&text).expect("read back"), options);
    assert!(serde_json::from_str::<RuleOptions>(r#"{"constant":{"fixed":true}}"#).is_err());
}

/// Review 5 (follow-up): only the map form is read; the array `[false]` is refused.
#[test]
fn g6_the_array_form_of_the_constant_rule_is_refused() {
    assert!(serde_json::from_str::<ConstantRule>("[false]").is_err());
    assert!(serde_json::from_str::<ConstantRule>("false").is_err());
    assert_eq!(
        serde_json::from_str::<ConstantRule>(r#"{"fixed":false}"#).unwrap(),
        ConstantRule::Off
    );
}

/// FREQ is limited in a room without any restriction.
#[test]
fn p3_every_room_limits_freq() {
    let rules = RoomRules::default();
    let with = |freq| {
        let extras = bmz_arena_proto::PlayExtras { freq, ..Default::default() };
        rules.check(&PlayOptions { extras, ..Default::default() })
    };
    for freq in [-1, 13, i8::MIN] {
        let violation = with(freq).expect_err("outside");
        assert_eq!((violation.item, violation.actual), (RuleItem::Freq, freq.to_string()));
    }
    assert!(with(0).is_ok());
    assert!(with(12).is_ok());
}

/// The numbers are on the wire, so they cannot be changed.
#[test]
fn p4_the_assist_bits_are_fixed() {
    use bmz_arena_proto::assist::*;
    assert_eq!([EXPAND_JUDGE, SCROLL_REMOVE, LONGNOTE_REMOVE, BPM_GUIDE], [1, 2, 8, 32]);
    assert_eq!([MINE_REMOVE, EXTRA_NOTE, AUTO_SCRATCH, LONGNOTE_ADD], [64, 128, 256, 512]);
}

#[test]
fn p5_what_differs_between_plays() {
    use bmz_arena_proto::{
        PlayExtras, PlayId, SeatPlay, SeatResult, branches_differ, conditions_differ,
    };
    let base = SeatResult {
        play_id: PlayId(1),
        ex: 10,
        max_ex: 20,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        clear: Some(5),
        forfeited: false,
        play: SeatPlay::default(),
    };
    let differ = |other: SeatResult| conditions_differ(&[(1, base.clone()), (2, other)]);
    // The play, the score and the lamp are not conditions.
    let same = SeatResult { play_id: PlayId(2), ex: 1, clear: None, ..base.clone() };
    assert!(!differ(same));
    assert!(!differ(SeatResult { rule_mode: " Beatoraja ".into(), ..base.clone() }));
    assert!(differ(SeatResult { rule_mode: "lr2".into(), ..base.clone() }));
    // The LN MODE is a setting; what was played is compared, in `play`.
    assert!(!differ(SeatResult { ln_policy: "force_cn".into(), ..base.clone() }));
    assert!(differ(SeatResult { max_ex: 22, ..base.clone() }));
    let branch = SeatPlay { branch: 1, ..Default::default() };
    assert!(differ(SeatResult { play: branch, ..base.clone() }));
    let freq = SeatPlay {
        extras: PlayExtras { freq: 1, ..Default::default() },
        branch: 0,
        ..Default::default()
    };
    assert!(differ(SeatResult { play: freq, ..base.clone() }));
    assert!(!conditions_differ(&[(1, base.clone())]));
    assert!(!conditions_differ(&[]));

    assert!(!branches_differ([SeatPlay::default(), freq].into_iter()));
    assert!(branches_differ([SeatPlay::default(), branch].into_iter()));
    assert!(!branches_differ([branch].into_iter()));
    assert!(!branches_differ(std::iter::empty()));
}

#[test]
fn the_long_note_kind_played_is_compared_not_the_ln_mode() {
    let result = |ln_policy: &str, played_ln| SeatResult {
        play_id: PlayId(1),
        ex: 1,
        max_ex: 2,
        rule_mode: "beatoraja".into(),
        ln_policy: ln_policy.into(),
        clear: None,
        forfeited: false,
        play: SeatPlay { played_ln, ..Default::default() },
    };
    let differ = |a, b| conditions_differ(&[(1, a), (2, b)]);
    assert!(differ(result("auto", PlayedLn::Cn), result("auto", PlayedLn::Hcn)));
    assert!(differ(result("auto", PlayedLn::Ln), result("auto", PlayedLn::NoLn)));
    // A chart without long notes: the LN MODE changes nothing.
    assert!(!differ(result("auto", PlayedLn::NoLn), result("force_cn", PlayedLn::NoLn)));
    // `Ln` is not the default, so it is sent.
    let sent = serde_json::to_value(result("auto", PlayedLn::Ln).play).unwrap();
    assert_eq!(sent["played_ln"], "ln");
    let newer: SeatPlay = serde_json::from_str(r#"{"played_ln":"new_kind"}"#).unwrap();
    assert_eq!(newer.played_ln, PlayedLn::Unknown);
}

#[test]
fn an_empty_2p_arrange_passes_only_for_one_side() {
    let rules = with(|o| o.arrange = Some(Restriction::Fixed("mirror".into())));
    let check = |arrange_2p: &str, sides| {
        let options = PlayOptions {
            arrange_2p: arrange_2p.into(),
            sides,
            ..options("mirror", "dx", "auto", None, false)
        };
        rules.check(&options).map_err(|v| (v.item, v.actual))
    };
    let refused = |actual: &str| Err((RuleItem::Arrange, actual.to_string()));
    for sides in [0, 1, 2, 3] {
        assert_eq!(check("mirror", sides), Ok(()), "{sides}");
        assert_eq!(check("random", sides), refused("random"), "{sides}");
    }
    for none in ["", " ", "off", " OFF "] {
        assert_eq!(check(none, 1), Ok(()), "{none:?}");
    }
    for sides in [0, 2, 3] {
        assert_eq!(check("", sides), refused(""), "{sides}");
        assert_eq!(check("off", sides), refused("off"), "{sides}");
    }
    // A room that leaves ARRANGE free looks at neither.
    let free = PlayOptions { sides: 2, ..options("random", "dx", "auto", None, false) };
    assert_eq!(RoomRules::default().check(&free), Ok(()));
}

#[test]
fn sides_is_zero_when_not_sent_and_round_trips() {
    let sent = r#"{"arrange":"off","rule_mode":"dx","ln_mode":"auto"}"#;
    let read: PlayOptions = serde_json::from_str(sent).expect("old form");
    assert_eq!(read.sides, 0);
    for sides in [0, 1, 2] {
        let options = PlayOptions { sides, ..read.clone() };
        let text = serde_json::to_string(&options).expect("text");
        assert_eq!(serde_json::from_str::<PlayOptions>(&text).expect("back"), options);
    }
}
