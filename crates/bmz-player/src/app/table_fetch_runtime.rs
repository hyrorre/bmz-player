use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use anyhow::Result;

use crate::bootstrap::BootstrappedApp;
use crate::config::app_config::AppConfig;
use crate::i18n::{FluentArgs, Localizer};
use crate::ir::table::RianTableIdentity;
use crate::storage::difficulty_table_db::DifficultyTableRecord;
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

/// 取得できなかった表を左上に並べる上限。超えた分は件数だけを示す。
const FAILED_TABLE_NAME_LIMIT: usize = 3;

/// 通常の難易度表の取得結果を、左上に表示する文にする。
///
/// 1件だけなら表名を出し、取得できなかった表があれば2行目に表名を並べる。
/// まだ一度も取得できていない表は表名を持たないため、BMZ メニューの一覧と同じくURLで示す。
pub(super) fn table_fetch_result_message(
    outcomes: &[TableFetchOutcome],
    known_tables: &[DifficultyTableRecord],
    text: Localizer,
) -> Option<String> {
    let mut succeeded = Vec::new();
    let mut failed = Vec::new();
    for outcome in outcomes {
        match outcome {
            TableFetchOutcome::Succeeded(success) if !success.name.trim().is_empty() => {
                succeeded.push(success.name.clone())
            }
            TableFetchOutcome::Succeeded(success) => succeeded.push(success.url.clone()),
            TableFetchOutcome::Failed(failure) => {
                failed.push(known_table_name(&failure.url, known_tables))
            }
        }
    }
    let mut args = FluentArgs::new();
    let summary = match (succeeded.as_slice(), failed.as_slice()) {
        ([], []) => return None,
        ([name], []) => {
            args.set("name", name.as_str());
            text.format("toast-table-fetch-updated-one", &args)
        }
        (names, []) => {
            args.set("count", names.len());
            text.format("toast-table-fetch-updated", &args)
        }
        ([], [name]) => {
            args.set("name", name.as_str());
            return Some(text.format("toast-table-fetch-failed-one", &args));
        }
        ([], names) => {
            args.set("count", names.len());
            text.format("toast-table-fetch-failed", &args)
        }
        (updated, missing) => {
            args.set("succeeded", updated.len());
            args.set("failed", missing.len());
            text.format("toast-table-fetch-partial", &args)
        }
    };
    if failed.is_empty() {
        return Some(summary);
    }
    let mut args = FluentArgs::new();
    args.set(
        "names",
        failed
            .iter()
            .take(FAILED_TABLE_NAME_LIMIT)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" / "),
    );
    let hidden = failed.len().saturating_sub(FAILED_TABLE_NAME_LIMIT);
    let names = if hidden == 0 {
        text.format("toast-table-fetch-failed-names", &args)
    } else {
        args.set("more", hidden);
        text.format("toast-table-fetch-failed-names-more", &args)
    };
    Some(format!("{summary}\n{names}"))
}

fn known_table_name(source_url: &str, known_tables: &[DifficultyTableRecord]) -> String {
    known_tables
        .iter()
        .find(|table| table.source_url == source_url && !table.name.trim().is_empty())
        .map_or_else(|| source_url.to_owned(), |table| table.name.clone())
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
    fn table_fetch_result_message_names_tables_and_lists_failures() {
        use crate::table_cmd::{TableFetchFailure, TableFetchSuccess};

        let text = Localizer::new(AppLocale::Ja);
        let success = |name: &str| {
            TableFetchOutcome::Succeeded(TableFetchSuccess {
                url: format!("https://example.com/{name}.json"),
                name: name.into(),
                symbol: String::new(),
                entries: 1,
                courses: 0,
            })
        };
        let failure = |url: &str| {
            TableFetchOutcome::Failed(TableFetchFailure {
                url: url.into(),
                error: "HTTP 404".into(),
            })
        };
        let known = [DifficultyTableRecord {
            id: 1,
            source_url: "https://example.com/known.json".into(),
            name: "既知の表".into(),
            symbol: String::new(),
            level_order: Vec::new(),
            fetched_at: 0,
        }];
        let message =
            |outcomes: &[TableFetchOutcome]| table_fetch_result_message(outcomes, &known, text);

        assert_eq!(message(&[]), None);
        assert_eq!(
            message(&[success("Stella")]).as_deref(),
            Some("難易度表「Stella」を更新しました")
        );
        assert_eq!(
            message(&[success("Stella"), success("Satellite")]).as_deref(),
            Some("難易度表を更新しました（2件）")
        );
        assert_eq!(
            message(&[failure("https://example.com/known.json")]).as_deref(),
            Some("難易度表「既知の表」を取得できませんでした")
        );
        // 一度も取得できていない表はURLで示す。
        assert_eq!(
            message(&[
                success("Stella"),
                failure("https://example.com/known.json"),
                failure("https://example.com/new.json"),
            ])
            .as_deref(),
            Some(
                "難易度表を1件更新しました。2件は取得できませんでした\n\
                 取得できなかった表: 既知の表 / https://example.com/new.json"
            )
        );
        let failures: Vec<_> =
            (1..=5).map(|index| failure(&format!("https://example.com/{index}.json"))).collect();
        assert_eq!(
            message(&failures).as_deref(),
            Some(
                "難易度表を取得できませんでした（5件）\n\
                 取得できなかった表: https://example.com/1.json / https://example.com/2.json / \
                 https://example.com/3.json ほか2件"
            )
        );
        assert_eq!(
            table_fetch_result_message(
                &[success("Stella"), success("Satellite")],
                &known,
                Localizer::new(AppLocale::En)
            )
            .as_deref(),
            Some("Updated 2 difficulty tables")
        );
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
