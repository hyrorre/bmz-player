use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use anyhow::Result;

use crate::bootstrap::BootstrappedApp;
use crate::config::app_config::AppConfig;
use crate::i18n::{FluentArgs, Localizer};
use crate::ir::table::RianTableIdentity;
use crate::table_cmd::{
    TableFetchDownloadBatchResult, TableFetchDownloadOutcome, TableFetchOutcome,
};

#[path = "table_fetch_runtime/store.rs"]
mod store;
pub(super) use store::{PendingTableStore, TableStoreCompletion};

pub(super) enum TableFetchWorkerEvent {
    Downloaded(TableFetchDownloadOutcome),
    Finished(Result<TableFetchDownloadBatchResult>),
}

pub(super) struct TableFetchProgress {
    pub(super) label: String,
    pub(super) total: usize,
    pub(super) completed: usize,
    pub(super) succeeded: usize,
    pub(super) failed: usize,
    pub(super) outcomes: Vec<TableFetchOutcome>,
}

pub(super) struct RianTableFetchWorkerResult {
    pub(super) generation: u64,
    pub(super) identity: RianTableIdentity,
    pub(super) result: RianTableFetchOutcome,
}

pub(super) enum RianTableFetchOutcome {
    Completed(Result<Vec<crate::difficulty_table::FetchedDifficultyTable>>),
    Paused,
}

/// 通常の難易度表と rianIR 表を取得する background worker のライフサイクル。
///
/// DB保存は同時1件のworkerへ渡す。開始と結果の適用はSelect中だけ行う。
pub(super) struct TableFetchRuntime {
    pub(super) startup_pending: bool,
    pub(super) pending: Option<Receiver<TableFetchWorkerEvent>>,
    pub(super) pending_store: Option<PendingTableStore>,
    pub(super) pending_urls: HashSet<String>,
    pub(super) queued_urls: Vec<String>,
    pub(super) progress: Option<TableFetchProgress>,
    completed_previous_batches: usize,
    pub(super) rian_identity: Option<RianTableIdentity>,
    pub(super) rian_generation: u64,
    pub(super) pending_rian: Option<Receiver<RianTableFetchWorkerResult>>,
    pub(super) rian_last_started_at: Option<Instant>,
    pub(super) rian_next_refresh_at: Option<Instant>,
    /// Play/Decide/Result中に要求されたrefreshを次のSelectまで保持する。
    pub(super) rian_refresh_queued: bool,
    /// queued refreshに手動要求が1件でも含まれる場合は短いcooldownを適用する。
    pub(super) rian_refresh_manual: bool,
}

impl TableFetchRuntime {
    pub(super) fn new(startup_pending: bool, rian_identity: Option<RianTableIdentity>) -> Self {
        Self {
            startup_pending,
            pending: None,
            pending_store: None,
            pending_urls: HashSet::new(),
            queued_urls: Vec::new(),
            progress: None,
            completed_previous_batches: 0,
            rian_identity,
            rian_generation: 0,
            pending_rian: None,
            rian_last_started_at: None,
            rian_next_refresh_at: None,
            rian_refresh_queued: false,
            rian_refresh_manual: false,
        }
    }

    pub(super) fn filter_new_urls(&self, urls: Vec<String>) -> Vec<String> {
        let mut seen = HashSet::new();
        urls.into_iter()
            .filter(|url| seen.insert(url.clone()))
            .filter(|url| !self.pending_urls.contains(url))
            .filter(|url| !self.queued_urls.iter().any(|queued| queued == url))
            .collect()
    }

    pub(super) fn finish_batch(&mut self, completed: usize) {
        self.pending_urls.clear();
        self.progress = None;
        if self.queued_urls.is_empty() {
            self.completed_previous_batches = 0;
        } else {
            self.completed_previous_batches += completed;
        }
    }

    pub(super) fn status_text(&self, text: Localizer, can_fetch: bool) -> Option<String> {
        if self.progress.is_none() && self.queued_urls.is_empty() {
            return None;
        }
        let (completed, total) = self.progress.as_ref().map_or((0, 0), |p| (p.completed, p.total));
        let mut args = FluentArgs::new();
        args.set("done", self.completed_previous_batches + completed);
        args.set("total", self.completed_previous_batches + total + self.queued_urls.len());
        let key = if can_fetch && self.progress.is_some() {
            "table-fetch-progress"
        } else {
            "table-fetch-queued"
        };
        Some(text.format(key, &args))
    }
}

pub(super) fn startup_difficulty_table_fetch_urls_for_boot(
    boot: &BootstrappedApp,
    startup: std::time::Instant,
) -> Vec<String> {
    startup_difficulty_table_fetch_urls(&boot.app_config, || {
        let phase =
            super::StartupPhase::begin(startup, "startup_difficulty_table_download_metadata");
        match phase.result(boot.library_db.list_difficulty_table_sources_with_current_metadata()) {
            Ok(source_urls) => source_urls.into_iter().collect(),
            Err(error) => {
                tracing::warn!(%error, "failed to list difficulty tables with current metadata");
                HashSet::new()
            }
        }
    })
}

fn startup_difficulty_table_fetch_urls(
    app_config: &AppConfig,
    load_cached_urls: impl FnOnce() -> HashSet<String>,
) -> Vec<String> {
    let mut enabled = app_config.tables.sources.iter().filter(|source| source.enabled).peekable();
    if enabled.peek().is_none() {
        return Vec::new();
    }
    let cached =
        if app_config.tables.auto_fetch_on_startup { HashSet::new() } else { load_cached_urls() };
    enabled
        .filter(|source| !cached.contains(&source.url))
        .map(|source| source.url.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::{DifficultyTableSource, DifficultyTablesConfig};
    use crate::i18n::AppLocale;

    #[test]
    fn table_fetch_status_tracks_queued_active_and_finished_work() {
        let mut runtime = TableFetchRuntime::new(false, None);
        let text = Localizer::new(AppLocale::Ja);
        let active_batch = || TableFetchProgress {
            label: "fetch test".into(),
            total: 1,
            completed: 0,
            succeeded: 0,
            failed: 0,
            outcomes: Vec::new(),
        };
        assert_eq!(runtime.status_text(text, true), None);
        runtime.progress = Some(active_batch());
        assert_eq!(runtime.status_text(text, true).as_deref(), Some("難易度表を取得中（0 / 1件）"));

        runtime.queued_urls.push("https://example.com/next".into());
        assert_eq!(runtime.status_text(text, true).as_deref(), Some("難易度表を取得中（0 / 2件）"));
        assert_eq!(
            runtime.status_text(text, false).as_deref(),
            Some("難易度表の取得待ち（0 / 2件）")
        );
        runtime.progress.as_mut().unwrap().completed = 1;
        runtime.finish_batch(1);
        assert_eq!(
            runtime.status_text(text, true).as_deref(),
            Some("難易度表の取得待ち（1 / 2件）")
        );
        runtime.queued_urls.clear();
        runtime.progress = Some(active_batch());
        assert_eq!(runtime.status_text(text, true).as_deref(), Some("難易度表を取得中（1 / 2件）"));
        runtime.finish_batch(1);
        assert_eq!(runtime.status_text(text, true), None);

        runtime.progress = Some(active_batch());
        assert_eq!(runtime.status_text(text, true).as_deref(), Some("難易度表を取得中（0 / 1件）"));
    }

    #[test]
    fn startup_table_fetch_urls_include_unfetched_enabled_sources() {
        let config = AppConfig {
            tables: DifficultyTablesConfig {
                sources: vec![
                    DifficultyTableSource {
                        url: "https://example.com/fetched".to_string(),
                        enabled: true,
                    },
                    DifficultyTableSource {
                        url: "https://example.com/missing".to_string(),
                        enabled: true,
                    },
                    DifficultyTableSource {
                        url: "https://example.com/disabled".to_string(),
                        enabled: false,
                    },
                ],
                ..DifficultyTablesConfig::default()
            },
            ..AppConfig::default()
        };
        let fetched = HashSet::from(["https://example.com/fetched".to_string()]);

        assert_eq!(
            startup_difficulty_table_fetch_urls(&config, || fetched),
            vec!["https://example.com/missing".to_string()]
        );
    }

    #[test]
    fn startup_table_fetch_urls_include_all_enabled_sources_when_auto_fetch_is_on() {
        let config = AppConfig {
            tables: DifficultyTablesConfig {
                sources: vec![
                    DifficultyTableSource {
                        url: "https://example.com/fetched".to_string(),
                        enabled: true,
                    },
                    DifficultyTableSource {
                        url: "https://example.com/missing".to_string(),
                        enabled: true,
                    },
                    DifficultyTableSource {
                        url: "https://example.com/disabled".to_string(),
                        enabled: false,
                    },
                ],
                auto_fetch_on_startup: true,
                ..DifficultyTablesConfig::default()
            },
            ..AppConfig::default()
        };

        assert_eq!(
            startup_difficulty_table_fetch_urls(&config, || panic!("cache is not needed")),
            vec![
                "https://example.com/fetched".to_string(),
                "https://example.com/missing".to_string(),
            ]
        );
    }

    #[test]
    fn startup_table_fetch_skips_cache_lookup_without_enabled_sources() {
        let config = AppConfig {
            tables: DifficultyTablesConfig {
                sources: vec![DifficultyTableSource {
                    url: "https://example.com/disabled".to_string(),
                    enabled: false,
                }],
                ..DifficultyTablesConfig::default()
            },
            ..AppConfig::default()
        };
        assert!(
            startup_difficulty_table_fetch_urls(&config, || panic!("cache is not needed"))
                .is_empty()
        );
    }

    #[test]
    fn filter_new_urls_deduplicates_input_pending_and_queued_urls() {
        let mut runtime = TableFetchRuntime::new(false, None);
        runtime.pending_urls.insert("https://example.com/pending".to_string());
        runtime.queued_urls.push("https://example.com/queued".to_string());

        assert_eq!(
            runtime.filter_new_urls(vec![
                "https://example.com/pending".to_string(),
                "https://example.com/new".to_string(),
                "https://example.com/new".to_string(),
                "https://example.com/queued".to_string(),
                "https://example.com/another".to_string(),
            ]),
            vec!["https://example.com/new".to_string(), "https://example.com/another".to_string(),]
        );
    }
}
