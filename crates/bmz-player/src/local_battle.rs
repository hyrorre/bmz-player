//! Local battle deliberately imports only SP play preferences. The host retains
//! ownership of devices, chart rules, skins, audio and all persistence services.
use crate::config::profile_config::*;
use crate::paths::{AppPaths, resolve_profile_paths};
use anyhow::{Context, Result, ensure};
use bmz_core::lane::KeyMode;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
pub struct Player2Options {
    pub profile_id: Option<String>,
    pub name: String,
    created_at: i64,
    pub gauge: GaugeTypeConfig,
    pub gauge_auto_shift: GaugeAutoShiftConfig,
    pub bottom_shiftable_gauge: BottomShiftableGaugeConfig,
    pub random: RandomOptionConfig,
    pub s_random_correction: SRandomCorrectionConfig,
    pub auto_scratch: bool,
    pub input_offset_us: i64,
    pub visual_offset_auto_adjust: bool,
    pub mode5: PlayModeConfig,
    pub mode7: PlayModeConfig,
    pub classic_hispeed_step: f32,
    pub floating_hispeed_step: f32,
    pub hispeed_change_type: HispeedChangeTypeConfig,
    pub hispeed_change_ratio: f32,
    pub hispeed_transition_ms: u32,
}

impl Player2Options {
    pub fn from_profile(profile: &ProfileConfig, guest: bool) -> Self {
        let play = &profile.play;
        // Preload matching compares snapshots by value. A non-finite TOML
        // float must not make a player unequal to their own clone.
        let mode = |key_mode| {
            let mut mode = profile.play_mode_config(key_mode);
            if !mode.hispeed.is_finite() {
                mode.hispeed = default_mode_hispeed();
            }
            mode
        };
        let (gauge, gauge_auto_shift) = if play.gauge == GaugeTypeConfig::AutoShift {
            (GaugeTypeConfig::ExHard, GaugeAutoShiftConfig::BestClear)
        } else {
            (play.gauge, play.gauge_auto_shift)
        };
        Self {
            profile_id: (!guest).then(|| profile.id.clone()),
            name: if guest { "GUEST".to_owned() } else { profile.display_name.clone() },
            created_at: profile.created_at,
            gauge,
            gauge_auto_shift,
            bottom_shiftable_gauge: play.bottom_shiftable_gauge,
            random: play.random,
            s_random_correction: play.s_random_correction,
            auto_scratch: play.assist.auto_scratch,
            input_offset_us: profile.judge.input_offset_us,
            visual_offset_auto_adjust: profile.judge.visual_offset_auto_adjust,
            mode5: mode(KeyMode::K5),
            mode7: mode(KeyMode::K7),
            classic_hispeed_step: normalize_classic_hispeed_step(profile.lane.classic_hispeed_step),
            floating_hispeed_step: normalize_floating_hispeed_step(
                profile.lane.floating_hispeed_step,
            ),
            hispeed_change_type: profile.lane.hispeed_change_type,
            hispeed_change_ratio: normalize_hispeed_change_ratio(profile.lane.hispeed_change_ratio),
            hispeed_transition_ms: profile.lane.hispeed_transition_ms,
        }
    }

    pub fn mode(&self, mode: KeyMode) -> &PlayModeConfig {
        if mode == KeyMode::K5 { &self.mode5 } else { &self.mode7 }
    }

    pub fn mode_mut(&mut self, mode: KeyMode) -> &mut PlayModeConfig {
        if mode == KeyMode::K5 { &mut self.mode5 } else { &mut self.mode7 }
    }

    pub fn snapshot(&self, mode: KeyMode) -> bmz_render::snapshot::LocalBattleSnapshot {
        use crate::config::play::*;
        let lane = self.mode(mode);
        let lift = lane_unit_to_f32(lane.lift);
        let floating = match lane.floating_policy {
            FloatingPolicyConfig::Locked => true,
            FloatingPolicyConfig::Toggle => lane.hs_fix != HsFixConfig::Off,
            FloatingPolicyConfig::Disabled => false,
        };
        let normal_base = lane.base_hispeed == BaseHispeedConfig::Normal;
        let normal_hispeed_level = normalize_normal_hispeed_level(lane.normal_hispeed_level);
        let green = if normal_base && !floating {
            normal_hispeed_green_number(normal_hispeed_level)
        } else {
            lane.target_green_number.max(1)
        };
        bmz_render::snapshot::LocalBattleSnapshot {
            name: self.name.clone(),
            guest: self.profile_id.is_none(),
            gauge_type: gauge_type_from_config(self.gauge) as i32,
            bottom_shiftable_gauge: crate::skin_extension::bottom_shiftable_gauge_index(
                bottom_shiftable_gauge_from_config(self.bottom_shiftable_gauge),
            ) as i32,
            gauge_auto_shift: crate::skin_extension::gauge_auto_shift_index(
                gauge_auto_shift_from_config(self.gauge, self.gauge_auto_shift),
            ) as i32,
            hsfix: crate::skin_extension::hsfix_index(lane.hs_fix.into()) as i32,
            auto_scratch: self.auto_scratch,
            lane_cover: clamp_lane_cover_for_lift(
                lane_unit_to_f32(lane.sudden),
                if lane.lift_enabled { lift } else { 0.0 },
            ),
            hidden: lane_unit_to_f32(lane.hidden),
            lift,
            sudden_enabled: lane.lane_effect.sudden_enabled(),
            hidden_enabled: lane.lane_effect.hidden_enabled(),
            lift_enabled: lane.lift_enabled,
            constant_enabled: lane.constant_enabled,
            visual_offset_ms: (lane.visual_offset_us / 1000) as i32,
            visual_offset_auto_adjust: self.visual_offset_auto_adjust,
            hispeed: lane.hispeed,
            display_hispeed: lane.hispeed,
            floating,
            normal_hispeed_level,
            normal_base,
            target_green_number: lane.target_green_number,
            duration_ms: duration_ms_from_green_number(green) as i32,
            ..Default::default()
        }
    }

    pub fn play_profile(&self, host: &ProfileConfig, key_mode: KeyMode) -> ProfileConfig {
        let mut profile = host.clone();
        profile.clear_cli_play();
        profile.activate_play_mode(key_mode);
        profile.apply_editable_play_mode_config(self.mode(key_mode));
        profile.fill_zero_lane_cover_amounts();
        profile.play.auto_play = false;
        profile.play.gauge = self.gauge;
        profile.play.gauge_auto_shift = self.gauge_auto_shift;
        profile.play.bottom_shiftable_gauge = self.bottom_shiftable_gauge;
        profile.play.random = self.random;
        profile.play.assist.auto_scratch = self.auto_scratch;
        profile.judge.input_offset_us = self.input_offset_us;
        profile.judge.visual_offset_auto_adjust = self.visual_offset_auto_adjust;
        profile.lane.classic_hispeed_step = self.classic_hispeed_step;
        profile.lane.floating_hispeed_step = self.floating_hispeed_step;
        profile.lane.hispeed_change_type = self.hispeed_change_type;
        profile.lane.hispeed_change_ratio = self.hispeed_change_ratio;
        profile.lane.hispeed_transition_ms = self.hispeed_transition_ms;
        profile
    }
}

pub(crate) struct LocalBattleState {
    host_id: String,
    requested_id: Option<String>,
    // Only the config worker locks this. Each queued snapshot must compare
    // against the last *successful* write, even when jobs are coalesced.
    baseline: Arc<Mutex<Player2Options>>,
    pub save_enabled: bool,
    pub player: Player2Options,
    pub unavailable: bool,
}

fn profile_path(paths: &AppPaths, host_id: &str, id: &str) -> Result<std::path::PathBuf> {
    ensure!(!host_id.eq_ignore_ascii_case(id), "2P must be a different profile");
    let target = resolve_profile_paths(paths, id)?;
    // A symlink or junction must not redirect an opt-in write to another profile.
    let root = paths.profiles_dir.canonicalize()?;
    let expected = root.join(id).join("profile.toml");
    ensure!(target.profile_toml.canonicalize()? == expected, "invalid 2P profile path");
    Ok(target.profile_toml)
}

pub(crate) fn load_player(paths: &AppPaths, host_id: &str, id: &str) -> Result<Player2Options> {
    let path = profile_path(paths, host_id, id)?;
    let config = crate::config::load::load_profile_config(&path)?;
    ensure!(config.id == id, "2P profile ID mismatch");
    Ok(Player2Options::from_profile(&config, false))
}

impl LocalBattleState {
    pub fn new(paths: &AppPaths, host: &ProfileConfig) -> Self {
        let requested_id = host.local_battle.player2_profile_id.clone();
        let loaded = requested_id.as_ref().map(|id| load_player(paths, &host.id, id)).transpose();
        let unavailable = loaded.is_err();
        let player = match loaded {
            Ok(Some(player)) => player,
            result => {
                if let Err(error) = result {
                    tracing::warn!(%error, "2P profile unavailable, using GUEST");
                }
                // CLI changes live for one chart. They must not become the
                // guest's defaults when the players return to Select.
                if host.cli_play.is_some() {
                    let mut original = host.clone();
                    original.clear_cli_play();
                    Player2Options::from_profile(&original, true)
                } else {
                    Player2Options::from_profile(host, true)
                }
            }
        };
        Self {
            host_id: host.id.clone(),
            requested_id,
            baseline: Arc::new(Mutex::new(player.clone())),
            save_enabled: host.local_battle.save_player2_options,
            player,
            unavailable,
        }
    }

    /// Apply the explicit P2 override only to the attempt. Profile writes
    /// use the player's own unmodified arrangement, even with opt-in enabled.
    pub fn player_for_start(&self, host: &ProfileConfig) -> Player2Options {
        let mut player = self.player.clone();
        if host.cli_play.as_ref().is_some_and(|cli| cli.0.values.contains_key("arrange-2p")) {
            player.random = host.play.random2;
        }
        player
    }

    pub fn matches(&self, host: &ProfileConfig) -> bool {
        self.host_id == host.id && self.requested_id == host.local_battle.player2_profile_id
    }

    /// Recheck on entry, not per frame. Keep temporary edits only while the
    /// same participant is still available at the configured path.
    pub fn can_rejoin(&self, paths: &AppPaths, host: &ProfileConfig) -> bool {
        self.matches(host)
            && self.player.profile_id.as_deref().is_some_and(|id| {
                load_player(paths, &host.id, id)
                    .is_ok_and(|current| current.created_at == self.player.created_at)
            })
    }

    pub fn save_request(&self, paths: &AppPaths) -> Option<Player2Save> {
        let id = self.player.profile_id.as_deref()?;
        if !self.save_enabled || Some(id) != self.requested_id.as_deref() {
            return None;
        }
        Some(Player2Save {
            paths: paths.clone(),
            host_id: self.host_id.clone(),
            baseline: self.baseline.clone(),
            player: self.player.clone(),
        })
    }
}

pub(crate) struct Player2Save {
    paths: AppPaths,
    host_id: String,
    baseline: Arc<Mutex<Player2Options>>,
    player: Player2Options,
}

impl Player2Save {
    pub fn path(&self) -> std::path::PathBuf {
        self.paths
            .profiles_dir
            .join(self.player.profile_id.as_deref().unwrap_or_default())
            .join("profile.toml")
    }

    /// Re-read the target and patch only fields actually changed by 2P. This
    /// preserves edits by another window and even unknown TOML settings.
    pub fn write(&self) -> Result<()> {
        let mut baseline =
            self.baseline.lock().map_err(|_| anyhow::anyhow!("2P save interrupted"))?;
        if *baseline == self.player {
            return Ok(());
        }
        let id = self.player.profile_id.as_deref().context("missing 2P profile")?;
        let paths = &self.paths;
        let path = profile_path(paths, &self.host_id, id)?;
        let raw = std::fs::read_to_string(&path)?;
        let mut document: toml::Table = toml::from_str(&raw)?;
        let config = crate::config::load::parse_profile_config(&raw)?;
        ensure!(config.id == id, "2P profile ID mismatch");
        let current = Player2Options::from_profile(&config, false);
        ensure!(current.created_at == baseline.created_at, "2P profile was replaced");
        let before = &*baseline;
        let after = &self.player;
        macro_rules! update {
            ($key:ident, $($part:literal),+) => {
                if before.$key != after.$key {
                    ensure!(current.$key == before.$key || current.$key == after.$key, "2P setting changed on disk");
                    let mut table = &mut document;
                    $(table = child(table, $part)?;)+
                    table.insert(stringify!($key).into(), toml::Value::try_from(after.$key)?);
                }
            }
        }
        update!(random, "play");
        if config.play.gauge == GaugeTypeConfig::AutoShift
            && (before.gauge != after.gauge || before.gauge_auto_shift != after.gauge_auto_shift)
        {
            // The legacy value encodes both fields.
            ensure!(
                before.gauge == current.gauge
                    && before.gauge_auto_shift == current.gauge_auto_shift,
                "2P gauge changed on disk"
            );
            let play = child(&mut document, "play")?;
            play.insert("gauge".into(), toml::Value::try_from(after.gauge)?);
            play.insert("gauge_auto_shift".into(), toml::Value::try_from(after.gauge_auto_shift)?);
        }
        update!(gauge, "play");
        update!(gauge_auto_shift, "play");
        update!(bottom_shiftable_gauge, "play");
        update!(auto_scratch, "play", "assist");
        update!(visual_offset_auto_adjust, "judge");
        if document.get("version").and_then(toml::Value::as_integer).is_some_and(|v| v < 2)
            && [KeyMode::K5, KeyMode::K7].into_iter().any(|mode| {
                let (a, b) = (before.mode(mode), after.mode(mode));
                (a.lift, a.lift_enabled) != (b.lift, b.lift_enabled)
            })
        {
            migrate_legacy_lift(&mut document, &raw)?;
        }
        for mode in [KeyMode::K5, KeyMode::K7] {
            if before.mode(mode) == after.mode(mode) {
                continue;
            }
            let old = toml::Table::try_from(before.mode(mode))?;
            let latest = toml::Table::try_from(current.mode(mode))?;
            let modes = child(&mut document, "play_mode")?;
            let table = modes
                .entry(mode.play_map_key())
                .or_insert_with(|| toml::Value::Table(latest.clone()))
                .as_table_mut()
                .context("invalid 2P play mode")?;
            for (key, value) in toml::Table::try_from(after.mode(mode))? {
                if old.get(&key) == Some(&value) {
                    continue;
                }
                ensure!(
                    latest.get(&key) == old.get(&key) || latest.get(&key) == Some(&value),
                    "2P lane setting changed on disk"
                );
                match key.as_str() {
                    "classic_hispeed" => {
                        table.remove("hispeed");
                    }
                    "floating_target_green" => {
                        table.remove("target_green_number");
                    }
                    _ => {}
                }
                table.insert(key, value);
            }
        }
        let content = toml::to_string_pretty(&document)?;
        let _: ProfileConfig = toml::from_str(&content)?;
        ensure!(profile_path(paths, &self.host_id, id)? == path, "2P profile path changed");
        crate::config::save::save_patched_profile_config(&path, &raw, &content)?;
        baseline.clone_from(&self.player);
        Ok(())
    }
}

// A v1 enabled/zero LIFT reads as disabled/150. Patching only the changed
// field would lose the edit on the next load. Migrate the two fields in
// every existing slot, including the legacy fallback for missing slots,
// without serializing other normalized values or dropping unknown fields.
fn migrate_legacy_lift(document: &mut toml::Table, raw: &str) -> Result<()> {
    let mut profile: ProfileConfig = toml::from_str(raw)?;
    profile.migrate_enabled_zero_lift();
    let write = |table: &mut toml::Table, enabled: bool, amount: u32| {
        table.insert("lift_enabled".into(), enabled.into());
        table.insert("lift".into(), i64::from(amount).into());
    };
    write(child(document, "lane")?, profile.lane.lift_enabled, profile.lane.lift);
    for (key, mode) in profile.play_mode {
        write(child(child(document, "play_mode")?, &key)?, mode.lift_enabled, mode.lift);
    }
    document.insert("version".into(), i64::from(profile.version).into());
    Ok(())
}

fn child<'a>(table: &'a mut toml::Table, key: &str) -> Result<&'a mut toml::Table> {
    table
        .entry(key)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .context("invalid 2P profile section")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load::load_profile_config, save::save_profile_config};

    fn pair() -> (tempfile::TempDir, AppPaths, ProfileConfig, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let paths =
            AppPaths::from_dirs(root.clone(), root.clone(), root.join("cache"), root.join("logs"));
        let mut host = ProfileConfig::new_default("host", "1P", 1);
        host.local_battle.player2_profile_id = Some("second".into());
        let mut other = ProfileConfig::new_default("second", "対戦相手", 2);
        other.play.gauge = GaugeTypeConfig::Hard;
        other.play.random = RandomOptionConfig::Mirror;
        other.judge.input_offset_us = 17_000;
        other.judge.visual_offset_auto_adjust = false;
        other.lane.hispeed = 2.25;
        other.audio_mix.master_volume = 5;
        let path = resolve_profile_paths(&paths, &other.id).unwrap().profile_toml;
        save_profile_config(&path, &other).unwrap();
        (dir, paths, host, path)
    }

    #[test]
    fn local_battle_zero_covers_are_filled_only_for_the_enabled_play_mode() {
        let host = ProfileConfig::new_default("host", "Host", 1);
        let mut player = Player2Options::from_profile(&host, true);
        let lane = &mut player.mode7;
        lane.lane_effect = LaneEffectConfig::HiddenSudden;
        lane.lift_enabled = true;
        lane.sudden = 0;
        lane.hidden = 0;
        lane.lift = 0;
        let lane = player.play_profile(&host, KeyMode::K7).lane;
        assert_eq!([lane.sudden, lane.hidden, lane.lift], [DEFAULT_LANE_COVER_AMOUNT; 3]);
        assert_eq!(player.mode7.sudden, 0);
        player.mode7.lane_effect = LaneEffectConfig::Off;
        player.mode7.lift_enabled = false;
        let lane = player.play_profile(&host, KeyMode::K7).lane;
        assert_eq!([lane.sudden, lane.hidden, lane.lift], [0; 3]);
    }

    #[test]
    fn local_battle_preload_options_stay_comparable_with_nonfinite_profile_values() {
        let (_dir, _paths, mut host, _path) = pair();
        host.lane.hispeed = f32::NAN;
        host.lane.hispeed_change_ratio = f32::NAN;
        host.lane.floating_hispeed_step = f32::INFINITY;
        host.lane.classic_hispeed_step = f32::NAN;
        let player = Player2Options::from_profile(&host, false);
        assert_eq!(player, player.clone());
        assert!(player.mode7.hispeed.is_finite());
        assert_eq!(player.floating_hispeed_step, default_floating_hispeed_step());
        assert_eq!(player.classic_hispeed_step, default_classic_hispeed_step());
        assert_eq!(player.hispeed_change_ratio, default_hispeed_change_ratio());
    }

    #[test]
    fn local_battle_only_imports_player_preferences_and_keeps_guest_temporary() {
        let (_dir, paths, mut host, path) = pair();
        let mut battle = LocalBattleState::new(&paths, &host);
        assert!(!battle.unavailable);
        assert_eq!(battle.player.name, "対戦相手");
        assert_eq!(battle.player.mode7.hispeed, 2.25);
        let projected = battle.player.play_profile(&host, KeyMode::K7);
        assert_eq!(projected.id, "host");
        assert_eq!(projected.audio_mix.master_volume, host.audio_mix.master_volume);
        assert_eq!(projected.play.gauge, GaugeTypeConfig::Hard);
        assert_eq!(projected.play.random, RandomOptionConfig::Mirror);
        assert_eq!(projected.judge.input_offset_us, 17_000);
        battle.player.gauge = GaugeTypeConfig::Easy;
        assert!(battle.save_request(&paths).is_none());
        assert_eq!(load_profile_config(&path).unwrap().play.gauge, GaugeTypeConfig::Hard);
        host.local_battle.save_player2_options = true;
        for id in [None, Some("host"), Some("HOST"), Some("../second"), Some("missing")] {
            host.local_battle.player2_profile_id = id.map(str::to_string);
            let mut battle = LocalBattleState::new(&paths, &host);
            assert_eq!(battle.unavailable, id.is_some());
            assert!(battle.player.snapshot(KeyMode::K5).guest);
            battle.player.name.push('!');
            assert!(battle.save_request(&paths).is_none());
        }
        let mut mismatch = load_profile_config(&path).unwrap();
        mismatch.id = "someone_else".into();
        save_profile_config(&path, &mismatch).unwrap();
        host.local_battle.player2_profile_id = Some("second".into());
        assert!(LocalBattleState::new(&paths, &host).unavailable);
    }

    #[test]
    fn local_battle_cli_overrides_belong_only_to_the_requested_side_and_attempt() {
        let (_dir, paths, mut host, path) = pair();
        host.local_battle.save_player2_options = true;
        let before = host.play.clone();
        let mut options = crate::cli::PlayOverrides::default();
        options.values.insert("arrange".into(), serde_json::json!(RandomOptionConfig::Random));
        options.values.insert("gauge".into(), serde_json::json!(GaugeTypeConfig::Hazard));
        options.values.insert("arrange-2p".into(), serde_json::json!(RandomOptionConfig::HRandom));
        host.set_cli_play(options);
        let mut battle = LocalBattleState::new(&paths, &host);
        assert_eq!(battle.player_for_start(&host).random, RandomOptionConfig::HRandom);
        battle.player.gauge = GaugeTypeConfig::Easy;
        battle.save_request(&paths).unwrap().write().unwrap();
        let saved = load_profile_config(&path).unwrap();
        assert_eq!(saved.play.gauge, GaugeTypeConfig::Easy);
        assert_eq!(saved.play.random, RandomOptionConfig::Mirror);

        host.local_battle.player2_profile_id = None;
        let guest = LocalBattleState::new(&paths, &host);
        let attempt = guest.player_for_start(&host);
        assert_eq!(attempt.random, RandomOptionConfig::HRandom);
        assert_eq!(attempt.gauge, before.gauge);
        host.clear_cli_play();
        assert_eq!(guest.player_for_start(&host).random, before.random);
        assert_eq!(guest.player.gauge, before.gauge);
        assert_eq!(battle.player_for_start(&host).random, RandomOptionConfig::Mirror);
    }

    #[test]
    fn local_battle_reentry_checks_for_deleted_or_replaced_participant() {
        let (_dir, paths, host, path) = pair();
        let mut state = LocalBattleState::new(&paths, &host);
        state.player.gauge = GaugeTypeConfig::Hazard;
        assert!(state.can_rejoin(&paths, &host));
        let mut replacement = load_profile_config(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!state.can_rejoin(&paths, &host));
        assert!(LocalBattleState::new(&paths, &host).player.profile_id.is_none());
        replacement.created_at += 1;
        assert!(crate::config::save::create_profile_config(&path, &replacement).unwrap());
        assert!(!state.can_rejoin(&paths, &host));
    }

    #[test]
    fn local_battle_v1_lift_toggle_and_zero_amount_survive_reload() {
        let (_dir, paths, mut host, path) = pair();
        host.local_battle.save_player2_options = true;
        let mut old = load_profile_config(&path).unwrap();
        old.version = 1;
        old.lane.lift_enabled = true;
        old.lane.lift = 0;
        for mode in old.play_mode.values_mut() {
            mode.lift_enabled = true;
            mode.lift = 0;
        }
        old.play_mode.remove(KeyMode::K5.play_map_key());
        let raw = toml::to_string(&old).unwrap();
        std::fs::write(&path, format!("{raw}\n[future]\nuntouched = 7\n")).unwrap();
        let mut state = LocalBattleState::new(&paths, &host);
        assert!(!state.player.mode7.lift_enabled);
        state.player.mode7.lift_enabled = true;
        for amount in [DEFAULT_LANE_COVER_AMOUNT, 0] {
            state.player.mode7.lift = amount;
            state.save_request(&paths).unwrap().write().unwrap();
            let saved = load_profile_config(&path).unwrap();
            assert!(saved.lane.lift_enabled);
            assert_eq!(saved.lane.lift, amount);
            for key in [KeyMode::K5, KeyMode::K14] {
                let mode = saved.play_mode_config(key);
                assert!(!mode.lift_enabled);
                assert_eq!(mode.lift, DEFAULT_LANE_COVER_AMOUNT);
            }
            assert_eq!(saved.audio_mix.master_volume, 5);
            assert!(std::fs::read_to_string(&path).unwrap().contains("untouched = 7"));
        }
    }

    #[test]
    fn local_battle_opt_in_merges_only_changed_fields_and_checks_identity() {
        let (_dir, paths, mut host, path) = pair();
        host.local_battle.save_player2_options = true;
        let mut battle = LocalBattleState::new(&paths, &host);
        let before = load_profile_config(&path).unwrap();
        let mut edited = before.clone();
        edited.display_name = "Changed externally".into();
        edited.audio_mix.master_volume = 11;
        edited.play.random = RandomOptionConfig::Random;
        edited.lane.lift = 231;
        save_profile_config(&path, &edited).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{raw}\n[future]\nuntouched = 7\n")).unwrap();
        battle.player.gauge = GaugeTypeConfig::ExHard;
        battle.player.gauge_auto_shift = GaugeAutoShiftConfig::BestClear;
        battle.player.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Easy;
        battle.player.auto_scratch = true;
        battle.player.visual_offset_auto_adjust = true;
        battle.player.mode7.hispeed = 3.75;
        battle.player.mode5.target_green_number = 333;
        battle.player.mode5.visual_offset_us = -12_000;
        let first = battle.save_request(&paths).unwrap();
        let window = load_profile_config(&path).unwrap();
        battle.player.gauge = GaugeTypeConfig::Normal;
        let second = battle.save_request(&paths).unwrap();
        first.write().unwrap();
        second.write().unwrap();
        // The regular profile window cannot overwrite the participant's edits
        // with the old snapshot, even if that window is in the same process.
        assert!(save_profile_config(&path, &window).is_err());
        let now = load_profile_config(&path).unwrap();
        assert_eq!(now.play.gauge, GaugeTypeConfig::Normal);
        assert_eq!(now.play.gauge_auto_shift, GaugeAutoShiftConfig::BestClear);
        assert_eq!(now.play.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Easy);
        assert!(now.play.assist.auto_scratch);
        assert!(now.judge.visual_offset_auto_adjust);
        assert_eq!(now.lane.hispeed, 3.75);
        assert_eq!(now.lane.lift, 231);
        assert_eq!(now.play_mode_config(KeyMode::K5).target_green_number, 333);
        assert_eq!(now.play_mode_config(KeyMode::K5).visual_offset_us, -12_000);
        assert_eq!(now.play_mode_config(KeyMode::K14), before.play_mode_config(KeyMode::K14));
        assert_eq!(now.display_name, edited.display_name);
        assert_eq!(now.audio_mix.master_volume, 11);
        assert_eq!(now.play.random, RandomOptionConfig::Random);
        assert!(std::fs::read_to_string(&path).unwrap().contains("untouched = 7"));
        // Conflicting edits fail as a unit, including otherwise safe edits.
        battle.player.random = RandomOptionConfig::SRandom;
        battle.player.mode7.hispeed = 4.0;
        let raw = std::fs::read(&path).unwrap();
        assert!(battle.save_request(&paths).unwrap().write().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), raw);
        battle.player.random = RandomOptionConfig::Mirror;
        let mut replacement = now;
        replacement.created_at += 1;
        save_profile_config(&path, &replacement).unwrap();
        assert!(battle.save_request(&paths).unwrap().write().is_err());
        assert_eq!(load_profile_config(&path).unwrap().lane.hispeed, 3.75);
    }
}
