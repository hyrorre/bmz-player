//! LR2 select data of the selected chart: same-folder difficulties for the level bar
//! (number 45..49, option 70..79 / 500..565, bargraph 105..109) and the clear-option
//! history (option 118..149).

use crate::storage::score_db::BestScoreSummary;
use bmz_render::scene::SelectSameFolderDifficulty;

use super::*;

/// A list reload installs the loader's cache. Until then, saving a score updates
/// the cached difficulty lamp and invalidates that chart's clear-option history.
#[derive(Debug, Default)]
pub(super) struct Lr2SelectCache {
    same_folder: HashMap<String, CachedQuery<[SelectSameFolderDifficulty; 5]>>,
    option_history: HashMap<i64, CachedQuery<u32>>,
}

#[derive(Debug)]
struct CachedQuery<T> {
    value: Option<T>,
    queried_at: Instant,
}

impl<T: Copy> CachedQuery<T> {
    fn cached(&self, now: Instant) -> Option<Option<T>> {
        // Busy/unavailable DBs must not be queried and logged every frame.
        (self.value.is_some() || now.duration_since(self.queried_at) < Duration::from_secs(1))
            .then_some(self.value)
    }
}

impl Lr2SelectCache {
    pub(super) fn score_saved(&mut self, chart: &ChartListItem, best: Option<&BestScoreSummary>) {
        self.option_history.remove(&chart.chart_id);
        if let Some(slots) =
            self.same_folder.get_mut(&chart.folder_path).and_then(|cached| cached.value.as_mut())
            && let Some(index) = difficulty_code(&chart.difficulty_name).checked_sub(1)
            && let Some(clear) = best.and_then(|best| ClearType::from_label(&best.clear_type))
        {
            let slot = &mut slots[usize::from(index)];
            slot.clear_index = slot.clear_index.max(clear as i64);
        }
    }

    pub(super) fn folder_difficulties(
        &mut self,
        library: &LibraryDatabase,
        scores: &ScoreDatabase,
        folder: &str,
        ln_policy: LnPolicySetting,
        rule: impl Into<crate::config::profile_config::ScoreModes> + Copy,
    ) -> Option<[SelectSameFolderDifficulty; 5]> {
        if let Some(slots) =
            self.same_folder.get(folder).and_then(|cached| cached.cached(Instant::now()))
        {
            return slots;
        }
        let slots = crate::screens::select_model::same_folder_difficulties(
            library, scores, folder, ln_policy, rule,
        )
        .inspect_err(|error| tracing::warn!(%error, folder, "failed to load same-folder charts"))
        .ok();
        self.same_folder
            .insert(folder.to_owned(), CachedQuery { value: slots, queried_at: Instant::now() });
        slots
    }
}

use super::difficulty_table_memberships::{
    ChartTableHashes, MembershipSources, SelectedChartDifficultyTables,
};
use bmz_render::snapshot::DifficultyTableMemberships;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct ChartDetails {
    pub(super) difficulties: Option<[SelectSameFolderDifficulty; 5]>,
    pub(super) history: Option<u32>,
    pub(super) memberships: DifficultyTableMemberships,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    generation: u64,
    hashes: ChartTableHashes,
    chart_id: Option<i64>,
    key: Option<ScoreKey>,
    ln: LnPolicySetting,
    rule: crate::config::profile_config::ScoreModes,
}

struct Request {
    selection: Selection,
    folder: Option<String>,
    history: Option<ChartListItem>,
    replay: Option<ScoreKey>,
    sources: Option<MembershipSources>,
}

struct Loaded {
    selection: Selection,
    lr2: Lr2SelectCache,
    slots: Option<(ScoreKey, Option<[bool; 4]>)>,
    tables: Option<SelectedChartDifficultyTables>,
}

impl Request {
    fn load(self, library: &LibraryDatabase, scores: &ScoreDatabase) -> Loaded {
        let selection = self.selection;
        let mut lr2 = Lr2SelectCache::default();
        if let Some(folder) = self.folder {
            lr2.folder_difficulties(library, scores, &folder, selection.ln, selection.rule);
        }
        if let Some(chart) = self.history {
            let value = crate::screens::select_model::lr2_clear_option_history(
                scores,
                &chart,
                selection.ln,
                selection.rule,
            )
            .inspect_err(|error| tracing::warn!(%error, "failed to load clear option history"))
            .ok();
            lr2.option_history
                .insert(chart.chart_id, CachedQuery { value, queried_at: Instant::now() });
        }
        let slots = self.replay.map(|key| {
            let slots = scores
                .replay_slots_for_chart(key)
                .inspect_err(|error| tracing::warn!(%error, "failed to load replay slots"))
                .ok()
                .map(|slots| slots.map(|s| s.is_some()));
            (key, slots)
        });
        let tables = self
            .sources
            .map(|sources| SelectedChartDifficultyTables::load(library, selection.hashes, sources));
        Loaded { selection, lr2, slots, tables }
    }
}

/// Submit only when idle. A fast scroll never builds a queue of old selections.
#[derive(Default)]
pub(super) struct DetailLoader {
    worker: Option<(mpsc::Sender<Request>, mpsc::Receiver<Loaded>)>,
    busy: bool,
    obsolete: bool,
    worker_retry: Option<Instant>,
    replay_retry: Option<(ScoreKey, Instant)>,
}

impl DetailLoader {
    pub(super) fn invalidate(&mut self) {
        self.obsolete = self.busy;
        self.worker_retry = None;
        self.replay_retry = None;
    }

    fn replay_ready(&self, key: ScoreKey, now: Instant) -> bool {
        self.replay_retry.is_none_or(|(failed, at)| failed != key || now >= at)
    }

    fn failed(&mut self) {
        self.worker = None;
        self.busy = false;
        self.worker_retry = Some(Instant::now() + Duration::from_secs(1));
    }

    fn request(&mut self, boot: &BootstrappedApp, request: Request) {
        if self.worker.is_none() {
            let library = boot.app_paths.library_db.clone();
            let scores = boot.profile_paths.score_db.clone();
            let (tx, requests) = mpsc::channel::<Request>();
            let (results, rx) = mpsc::channel();
            let spawn =
                std::thread::Builder::new().name("select-details".into()).spawn(move || {
                    let dbs = LibraryDatabase::open_read_only(&library).and_then(|db| {
                        Ok((db, ScoreDatabase::open_interactive_read_only(&scores)?))
                    });
                    let (library, scores) = match dbs {
                        Ok(dbs) => dbs,
                        Err(error) => {
                            tracing::warn!(%error, "failed to open select detail databases");
                            return;
                        }
                    };
                    for job in requests {
                        if results.send(job.load(&library, &scores)).is_err() {
                            break;
                        }
                    }
                });
            if let Err(error) = spawn {
                tracing::warn!(%error, "failed to start select details worker");
                self.failed();
                return;
            }
            self.worker = Some((tx, rx));
        }
        if self.worker.as_ref().unwrap().0.send(request).is_err() {
            self.failed();
            return;
        }
        self.worker_retry = None;
        self.busy = true;
        self.obsolete = false;
    }

    fn poll(&mut self, selection: Selection) -> Option<Loaded> {
        let (_, rx) = self.worker.as_ref()?;
        match rx.try_recv() {
            Ok(result) => {
                self.busy = false;
                if self.obsolete || result.selection != selection {
                    return None;
                }
                if let Some((key, slots)) = result.slots {
                    self.replay_retry =
                        slots.is_none().then(|| (key, Instant::now() + Duration::from_secs(1)));
                }
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.failed();
                None
            }
        }
    }
}

impl WinitApp {
    pub(super) fn select_chart_details(&self) -> ChartDetails {
        let Some(row) = self.selected_chart_row() else { return ChartDetails::default() };
        let chart = row.chart.as_ref();
        let play = &self.boot.profile_config.play;
        let hashes = ChartTableHashes { sha256: row.score_sha256(), md5: row.score_md5() };
        let selection = Selection {
            generation: self.select.selection_generation,
            hashes,
            chart_id: chart.map(|c| c.chart_id),
            key: self.selected_replay_key(),
            ln: play.ln_mode_policy,
            rule: self.boot.profile_config.score_modes(),
        };
        let revision = self.select.difficulty_table_revision;
        let mut loader = self.select.details.borrow_mut();
        let mut lr2 = self.select.lr2_select_cache.borrow_mut();
        let mut tables = self.select.difficulty_table_memberships.borrow_mut();
        if let Some(result) = loader.poll(selection) {
            lr2.same_folder.extend(result.lr2.same_folder);
            lr2.option_history.extend(result.lr2.option_history);
            if let Some((key, Some(slots))) = result.slots {
                self.select.replay_slot_cache.replace(Some((key, slots)));
            }
            if result.tables.is_some() {
                *tables = result.tables;
            }
        }
        let now = Instant::now();
        let difficulties = chart.and_then(|c| lr2.same_folder.get(&c.folder_path)?.cached(now));
        let history = chart.and_then(|c| lr2.option_history.get(&c.chart_id)?.cached(now));
        let memberships = tables.as_ref().and_then(|c| c.cached(&self.boot, hashes, revision));
        let replay = selection.key.filter(|key| {
            loader.replay_ready(*key, now)
                && self.select.replay_slot_cache.borrow().as_ref().is_none_or(|c| c.0 != *key)
        });
        let need_tables = memberships.is_none() && hashes != ChartTableHashes::default();
        if !loader.busy
            && loader.worker_retry.is_none_or(|at| now >= at)
            && (need_tables
                || replay.is_some()
                || (chart.is_some() && (difficulties.is_none() || history.is_none())))
        {
            loader.request(
                &self.boot,
                Request {
                    selection,
                    folder: chart.filter(|_| difficulties.is_none()).map(|c| c.folder_path.clone()),
                    history: chart.filter(|_| history.is_none()).cloned(),
                    replay,
                    sources: need_tables.then(|| MembershipSources::current(&self.boot, revision)),
                },
            );
        }
        ChartDetails {
            difficulties: difficulties.flatten(),
            history: history.flatten(),
            memberships: memberships.unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{best_score_with_replay, select_chart_row};

    #[test]
    fn details_worker_discards_moved_or_invalidated_selections_and_loads_current_chart() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let chart = select_chart_row(1).chart.unwrap();
        let selection = Selection {
            generation: 1,
            hashes: ChartTableHashes { sha256: Some(chart.sha256), md5: Some(chart.md5) },
            chart_id: Some(chart.chart_id),
            key: Some(ScoreKey::new(
                chart.sha256,
                crate::ln_policy::score_ln_policy(LnPolicySetting::AutoLn, chart.ln_profile),
            )),
            ln: LnPolicySetting::AutoLn,
            rule: RuleMode::Beatoraja.into(),
        };
        let mut loader = DetailLoader::default();
        for (current, invalidate) in [
            (Selection { generation: 2, ..selection }, false),
            (selection, true),
            (selection, false),
        ] {
            loader.request(
                &boot,
                Request {
                    selection,
                    folder: Some(chart.folder_path.clone()),
                    history: Some(chart.clone()),
                    replay: selection.key,
                    sources: Some(MembershipSources::current(&boot, 0)),
                },
            );
            if invalidate {
                loader.invalidate()
            }
            let start = Instant::now();
            let result = loop {
                let result = loader.poll(current);
                if !loader.busy {
                    break result;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            };
            if invalidate || current != selection {
                assert!(result.is_none());
                continue;
            }
            let result = result.unwrap();
            assert_eq!(result.slots.unwrap().1, Some([false; 4]));
            assert!(result.tables.unwrap().cached(&boot, selection.hashes, 0).is_some());
            assert!(result.lr2.same_folder.contains_key(&chart.folder_path));
            assert_eq!(result.lr2.option_history[&chart.chart_id].value, Some(0));
        }
    }

    #[test]
    fn failed_replay_read_only_delays_the_failed_score_key() {
        let key = ScoreKey::new(
            [1; 32],
            crate::ln_policy::score_ln_policy(
                LnPolicySetting::AutoLn,
                select_chart_row(1).chart.unwrap().ln_profile,
            ),
        );
        let other = ScoreKey { chart_sha256: [2; 32], ..key };
        let selection = Selection {
            key: Some(key),
            generation: 1,
            hashes: Default::default(),
            chart_id: Some(1),
            ln: LnPolicySetting::AutoLn,
            rule: RuleMode::Beatoraja.into(),
        };
        let (results, rx) = mpsc::channel();
        let mut loader = DetailLoader {
            worker: Some((mpsc::channel().0, rx)),
            busy: true,
            ..Default::default()
        };
        let failed = || Loaded {
            selection,
            lr2: Default::default(),
            slots: Some((key, None)),
            tables: None,
        };
        results.send(failed()).unwrap();
        assert!(loader.poll(Selection { generation: 2, ..selection }).is_none());
        assert!(loader.replay_retry.is_none());
        results.send(failed()).unwrap();
        let now = Instant::now();
        assert!(loader.poll(selection).is_some());
        assert!(loader.worker_retry.is_none());
        let (_, retry) = loader.replay_retry.unwrap();
        assert!(retry >= now + Duration::from_secs(1));
        assert!(!loader.replay_ready(key, now));
        assert!(loader.replay_ready(other, now));
        assert!(loader.replay_ready(key, retry));
        loader.invalidate();
        assert!(loader.replay_ready(key, now));
    }

    #[test]
    fn score_saved_updates_only_the_cached_difficulty_and_played_chart_history() {
        let mut chart = select_chart_row(1).chart.unwrap();
        chart.folder_path = "song".into();
        chart.difficulty_name = "HYPER".into();
        let now = Instant::now();
        let mut cache = Lr2SelectCache::default();
        let mut slots = [SelectSameFolderDifficulty::default(); 5];
        slots[2] = SelectSameFolderDifficulty { charts: 3, level: Some(10), clear_index: 1 };
        for folder in ["song", "other"] {
            cache
                .same_folder
                .insert(folder.into(), CachedQuery { value: Some(slots), queried_at: now });
        }
        for id in [chart.chart_id, 2] {
            cache.option_history.insert(id, CachedQuery { value: Some(1), queried_at: now });
        }
        let mut best = best_score_with_replay(180, "");
        best.clear_type = "Hard".into();
        cache.score_saved(&chart, Some(&best));
        assert!(!cache.option_history.contains_key(&chart.chart_id));
        assert_eq!(cache.option_history[&2].value, Some(1));
        assert_eq!(cache.same_folder["other"].value, Some(slots));
        slots[2].clear_index = ClearType::Hard as i64;
        assert_eq!(cache.same_folder["song"].value, Some(slots));
        best.clear_type = "Easy".into();
        cache.score_saved(&chart, Some(&best));
        assert_eq!(cache.same_folder["song"].value, Some(slots));
        chart.chart_id = 2;
        cache.score_saved(&chart, None);
        assert!(!cache.option_history.contains_key(&chart.chart_id));
        assert_eq!(cache.same_folder["song"].value, Some(slots));
    }

    #[test]
    fn failed_select_queries_retry_after_a_second_without_expiring_successes() {
        let now = Instant::now();
        let failed = CachedQuery::<u32> { value: None, queried_at: now };
        for frame in 0..240 {
            assert_eq!(failed.cached(now + Duration::from_micros(frame * 4_166)), Some(None));
        }
        assert_eq!(failed.cached(now + Duration::from_secs(1)), None);
        let successful = CachedQuery { value: Some(0), queried_at: now };
        assert_eq!(successful.cached(now + Duration::from_secs(60)), Some(Some(0)));
    }
}
