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
        rule: RuleMode,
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

impl WinitApp {
    pub(super) fn selected_same_folder_difficulties(
        &self,
    ) -> Option<[SelectSameFolderDifficulty; 5]> {
        let folder = &self.selected_chart_row()?.chart.as_ref()?.folder_path;
        self.select.lr2_select_cache.borrow_mut().folder_difficulties(
            &self.boot.library_db,
            &self.boot.score_db,
            folder,
            self.boot.profile_config.play.ln_mode_policy,
            self.boot.profile_config.play.rule_mode,
        )
    }

    /// LR2 clear-option history of the selected chart, cached per chart.
    pub(super) fn selected_lr2_option_history(&self) -> Option<u32> {
        let chart = self.selected_chart_row()?.chart.as_ref()?;
        if let Some(bits) = self
            .select
            .lr2_select_cache
            .borrow()
            .option_history
            .get(&chart.chart_id)
            .and_then(|cached| cached.cached(Instant::now()))
        {
            return bits;
        }
        let bits = crate::screens::select_model::lr2_clear_option_history(
            &self.boot.score_db,
            chart,
            self.boot.profile_config.play.ln_mode_policy,
            self.boot.profile_config.play.rule_mode,
        )
        .inspect_err(|error| tracing::warn!(%error, "failed to load clear option history"))
        .ok();
        self.select
            .lr2_select_cache
            .borrow_mut()
            .option_history
            .insert(chart.chart_id, CachedQuery { value: bits, queried_at: Instant::now() });
        bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{best_score_with_replay, select_chart_row};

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
