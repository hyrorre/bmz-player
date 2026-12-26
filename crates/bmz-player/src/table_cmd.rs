use std::collections::HashSet;
use std::future::Future;

use anyhow::{Result, bail};
use futures_util::stream::{self, Stream, StreamExt};

use crate::cli::{TableCommand, TableImportOptions};
use crate::config::app_config::DifficultyTableSource;
use crate::config::load::load_app_config;
use crate::config::save::update_app_config;
use crate::paths::{AppPaths, resolve_app_paths};
use crate::storage::library_db::LibraryDatabase;
use crate::storage::migration::migrate_library_db;

/// Upper bound for simultaneous difficulty-table source downloads.
///
/// A source may require an HTML page, a header JSON, and one or more data
/// files.  Limiting concurrent sources keeps first-run downloads responsive
/// without overwhelming table hosts.
pub const DIFFICULTY_TABLE_FETCH_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFetchSuccess {
    pub url: String,
    pub name: String,
    pub symbol: String,
    pub entries: usize,
    pub courses: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFetchFailure {
    pub url: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableFetchOutcome {
    Succeeded(TableFetchSuccess),
    Failed(TableFetchFailure),
}

/// App側のmaintenance workerが取得だけを済ませ、Selectへ戻ってからDBへ保存するための結果。
///
/// CLIは従来どおり取得直後に保存する。リアルタイム描画を持つAppだけがこの中間結果を使い、
/// Play中に`library.db`のwriter transactionを発生させない。
pub(crate) enum TableFetchDownloadOutcome {
    Succeeded(crate::difficulty_table::FetchedDifficultyTable),
    Failed(TableFetchFailure),
}

pub(crate) struct TableFetchDownloadBatchResult {
    pub(crate) requested: usize,
    pub(crate) remaining_urls: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableFetchReport {
    pub requested: usize,
    pub outcomes: Vec<TableFetchOutcome>,
}

impl TableFetchReport {
    pub fn succeeded_count(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| matches!(outcome, TableFetchOutcome::Succeeded(_)))
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| matches!(outcome, TableFetchOutcome::Failed(_)))
            .count()
    }
}

pub async fn run_table_command(cmd: TableCommand) -> Result<()> {
    let app_paths = resolve_app_paths()?;
    run_table_command_with_paths(cmd, &app_paths).await
}

pub async fn run_table_command_with_paths(cmd: TableCommand, app_paths: &AppPaths) -> Result<()> {
    match cmd {
        TableCommand::Add { url } => add_table(app_paths, &url).await,
        TableCommand::List => list_tables(app_paths),
        TableCommand::Fetch { url } => fetch_tables(app_paths, url.as_deref()).await,
        TableCommand::Import(options) => import_tables(app_paths, options).await,
    }
}

async fn add_table(app_paths: &AppPaths, url: &str) -> Result<()> {
    app_paths.ensure_dirs()?;

    update_app_config(&app_paths.config_toml, |config| {
        if config
            .tables
            .sources
            .iter()
            .any(|s| crate::difficulty_table::same_table_url(&s.url, url))
        {
            bail!("already configured: {url}");
        }
        config.tables.sources.push(DifficultyTableSource { url: url.to_string(), enabled: true });
        Ok(())
    })?;
    println!("Added {url} to config");

    migrate_library_db(&app_paths.library_db)?;
    let mut library_db = LibraryDatabase::open(&app_paths.library_db)?;

    fetch_table_url(url, &mut library_db).await?;
    println!("Stored.");

    Ok(())
}

fn list_tables(app_paths: &AppPaths) -> Result<()> {
    migrate_library_db(&app_paths.library_db)?;
    let library_db = LibraryDatabase::open(&app_paths.library_db)?;
    let tables = library_db.list_difficulty_tables()?;

    if tables.is_empty() {
        println!("No difficulty tables stored. Use `table add <URL>` to add one.");
        return Ok(());
    }

    for t in &tables {
        let levels = t.level_order.join(", ");
        println!("{} ({}) — levels: [{}]", t.name, t.symbol, levels);
    }
    Ok(())
}

async fn import_tables(app_paths: &AppPaths, options: TableImportOptions) -> Result<()> {
    let filter = crate::table_list::TableListFilter {
        tag1: options.tag1,
        tag2: options.tag2,
        search: options.search,
    };
    if options.apply && !options.all && filter.is_empty() {
        bail!("table import --apply requires --tag1, --tag2, --search, or --all");
    }

    let client = crate::difficulty_table::build_difficulty_table_client()?;
    let fetch = crate::table_list::fetch_table_list_with_client(&client, &options.url).await?;
    let entries = fetch.entries;
    if fetch.skipped > 0 {
        println!("Ignored {} invalid entries in the table list.", fetch.skipped);
    }
    let matched = crate::table_list::filter_table_list_entries(&entries, &filter);
    if matched.is_empty() {
        println!("No matching difficulty tables.");
        return Ok(());
    }

    println!("Matched {} difficulty table(s):", matched.len());
    for entry in &matched {
        print_table_list_entry(entry);
    }
    if !options.apply {
        println!();
        if filter.is_empty() && !options.all {
            println!(
                "Preview only. Add filters or --all, then re-run with --apply to add and fetch."
            );
        } else {
            println!("Preview only. Re-run with --apply to add and fetch.");
        }
        return Ok(());
    }

    app_paths.ensure_dirs()?;
    let existing_urls = if app_paths.config_toml.try_exists()? {
        load_app_config(&app_paths.config_toml)?
            .tables
            .sources
            .into_iter()
            .map(|source| source.url)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if matched.iter().all(|entry| {
        existing_urls.iter().any(|url| crate::difficulty_table::same_table_url(url, &entry.url))
    }) {
        println!("\nAll matched tables are already configured.");
        return Ok(());
    }

    let selected: HashSet<String> = matched.iter().map(|entry| entry.url.clone()).collect();
    let mut added = Vec::new();
    update_app_config(&app_paths.config_toml, |config| {
        added = crate::table_list::append_table_list_sources(
            &entries,
            &selected,
            &mut config.tables.sources,
        );
        Ok(())
    })?;
    if added.is_empty() {
        println!("\nAll matched tables are already configured.");
        return Ok(());
    }
    let skipped = selected.len().saturating_sub(added.len());
    println!("\nAdded {} table(s) to config.", added.len());
    if skipped > 0 {
        println!("Skipped {skipped} already configured.");
    }

    migrate_library_db(&app_paths.library_db)?;
    let mut library_db = LibraryDatabase::open(&app_paths.library_db)?;
    let report = fetch_table_urls_with_progress(added, &mut library_db, |outcome| {
        print_table_fetch_outcome(outcome);
    })
    .await?;
    println!("\n{} succeeded, {} failed.", report.succeeded_count(), report.failed_count());
    Ok(())
}

fn print_table_list_entry(entry: &crate::table_list::TableListEntry) {
    let tag1 = entry.tag1.as_deref().unwrap_or("");
    let tag2 = entry.tag2.as_deref().unwrap_or("");
    let tags = match (tag1.is_empty(), tag2.is_empty()) {
        (false, false) => format!(" [{tag1} / {tag2}]"),
        (false, true) => format!(" [{tag1}]"),
        (true, false) => format!(" [{tag2}]"),
        (true, true) => String::new(),
    };
    println!("{} ({}){} {}", entry.name, entry.symbol, tags, entry.url);
    let mut notes = Vec::new();
    if !entry.comment.is_empty() {
        notes.push(entry.comment.clone());
    }
    if !notes.is_empty() {
        println!("  {}", notes.join(" | "));
    }
}

async fn fetch_tables(app_paths: &AppPaths, url: Option<&str>) -> Result<()> {
    app_paths.ensure_dirs()?;

    migrate_library_db(&app_paths.library_db)?;
    let mut library_db = LibraryDatabase::open(&app_paths.library_db)?;

    if let Some(url) = url {
        fetch_table_url(url, &mut library_db).await?;
        return Ok(());
    }

    let app_config = if app_paths.config_toml.exists() {
        load_app_config(&app_paths.config_toml)?
    } else {
        Default::default()
    };

    let sources: Vec<_> = app_config.tables.sources.iter().filter(|s| s.enabled).collect();

    if sources.is_empty() {
        println!("No difficulty table sources configured. Use `table add <URL>` to add one.");
        return Ok(());
    }

    let urls = sources.iter().map(|source| source.url.clone()).collect();
    let report = fetch_table_urls(urls, &mut library_db).await?;
    for outcome in &report.outcomes {
        print_table_fetch_outcome(outcome);
    }

    println!("\n{} succeeded, {} failed.", report.succeeded_count(), report.failed_count());
    Ok(())
}

pub async fn fetch_table_url(url: &str, library_db: &mut LibraryDatabase) -> Result<()> {
    let report = fetch_table_urls(vec![url.to_string()], library_db).await?;
    let Some(outcome) = report.outcomes.into_iter().next() else {
        bail!("no difficulty table URL provided");
    };
    match outcome {
        TableFetchOutcome::Succeeded(success) => {
            print_table_fetch_success(&success);
            Ok(())
        }
        TableFetchOutcome::Failed(failure) => bail!("{}", failure.error),
    }
}

/// Fetches a batch of table sources concurrently and stores each completed
/// table through the provided single SQLite connection.
///
/// Network requests are bounded, but database writes remain sequential so the
/// main app and this worker do not contend with several SQLite writers.
pub async fn fetch_table_urls(
    urls: Vec<String>,
    library_db: &mut LibraryDatabase,
) -> Result<TableFetchReport> {
    fetch_table_urls_with_progress(urls, library_db, |_| {}).await
}

/// Same as [`fetch_table_urls`], reporting each completed source immediately.
///
/// The callback is invoked after a successful table has been committed, or
/// after the source has failed.  Consumers can therefore display reliable
/// progress without accessing the worker's SQLite connection.
pub async fn fetch_table_urls_with_progress<F>(
    urls: Vec<String>,
    library_db: &mut LibraryDatabase,
    mut on_outcome: F,
) -> Result<TableFetchReport>
where
    F: FnMut(&TableFetchOutcome),
{
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let urls = unique_table_urls(urls);
    let requested = urls.len();
    let client = crate::difficulty_table::build_difficulty_table_client()?;
    let mut pending = pending_table_fetches(urls, move |url| {
        let client = client.clone();
        async move {
            crate::difficulty_table::fetch_difficulty_table_with_client(&client, &url, now).await
        }
    });
    let mut outcomes = Vec::with_capacity(requested);

    while let Some((url, fetched)) = pending.next().await {
        let outcome = match fetched {
            Ok(table) => match store_fetched_table(library_db, &table) {
                Ok(success) => TableFetchOutcome::Succeeded(success),
                Err(error) => TableFetchOutcome::Failed(TableFetchFailure {
                    url,
                    error: format!("failed to store difficulty table: {error:#}"),
                }),
            },
            Err(error) => TableFetchOutcome::Failed(TableFetchFailure {
                url,
                error: format!("failed to fetch difficulty table: {error:#}"),
            }),
        };
        on_outcome(&outcome);
        outcomes.push(outcome);
    }

    Ok(TableFetchReport { requested, outcomes })
}

/// 難易度表を並行取得するが、DBには保存せず取得結果を順次呼び出し元へ渡す。
///
/// Appはこの関数をbackground workerで実行し、結果をSelect画面で受信したときだけ
/// 保存workerを開始する。Select外で届いた結果は次のSelectまで保留する。
/// Select中に開始済みのtransactionは画面遷移後もworker上で完了させる。
pub(crate) async fn download_table_urls_with_progress<F>(
    urls: Vec<String>,
    mut maintenance_allowed: tokio::sync::watch::Receiver<bool>,
    mut on_outcome: F,
) -> Result<TableFetchDownloadBatchResult>
where
    F: FnMut(TableFetchDownloadOutcome),
{
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let urls = unique_table_urls(urls);
    let requested = urls.len();
    let mut remaining_urls = urls.clone();
    let client = crate::difficulty_table::build_difficulty_table_client()?;
    let mut pending = pending_table_fetches(urls, move |url| {
        let client = client.clone();
        async move {
            crate::difficulty_table::fetch_difficulty_table_with_client(&client, &url, now).await
        }
    });

    loop {
        if !*maintenance_allowed.borrow() {
            break;
        }
        let next = tokio::select! {
            biased;
            changed = maintenance_allowed.changed() => {
                if changed.is_err() || !*maintenance_allowed.borrow() {
                    break;
                }
                continue;
            }
            next = pending.next() => next,
        };
        let Some((url, fetched)) = next else {
            break;
        };
        remaining_urls.retain(|remaining| remaining != &url);
        let outcome = match fetched {
            Ok(table) => TableFetchDownloadOutcome::Succeeded(table),
            Err(error) => TableFetchDownloadOutcome::Failed(TableFetchFailure {
                url,
                error: format!("failed to fetch difficulty table: {error:#}"),
            }),
        };
        on_outcome(outcome);
    }

    Ok(TableFetchDownloadBatchResult { requested, remaining_urls })
}

fn unique_table_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter().filter(|url| seen.insert(url.clone())).collect()
}

fn pending_table_fetches<F, Fut>(
    urls: Vec<String>,
    fetch: F,
) -> impl Stream<Item = (String, Result<crate::difficulty_table::FetchedDifficultyTable>)>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<crate::difficulty_table::FetchedDifficultyTable>>,
{
    stream::iter(urls.into_iter().map(move |url| {
        let future = fetch(url.clone());
        async move { (url, future.await) }
    }))
    .buffer_unordered(DIFFICULTY_TABLE_FETCH_CONCURRENCY)
}

pub(crate) fn store_fetched_table(
    library_db: &mut LibraryDatabase,
    table: &crate::difficulty_table::FetchedDifficultyTable,
) -> Result<TableFetchSuccess> {
    library_db.upsert_difficulty_table(table)?;

    Ok(TableFetchSuccess {
        url: table.source_url.clone(),
        name: table.name.clone(),
        symbol: table.symbol.clone(),
        entries: table.entries.len(),
        courses: table.courses.len(),
    })
}

fn print_table_fetch_outcome(outcome: &TableFetchOutcome) {
    match outcome {
        TableFetchOutcome::Succeeded(success) => print_table_fetch_success(success),
        TableFetchOutcome::Failed(failure) => println!("FAILED {}: {}", failure.url, failure.error),
    }
}

fn print_table_fetch_success(success: &TableFetchSuccess) {
    println!(
        "Fetched {}: {} ({}) — {} entries",
        success.url, success.name, success.symbol, success.entries
    );
    if success.courses > 0 {
        println!("  {} course(s) stored.", success.courses);
    }
}

#[cfg(test)]
#[path = "table_cmd/profile.rs"]
pub(crate) mod profile;

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn unique_table_urls_keeps_first_occurrence_order() {
        assert_eq!(
            unique_table_urls(vec![
                "https://example.com/a".to_string(),
                "https://example.com/b".to_string(),
                "https://example.com/a".to_string(),
            ]),
            vec!["https://example.com/a".to_string(), "https://example.com/b".to_string()]
        );
    }

    #[test]
    fn table_fetch_report_counts_each_outcome() {
        let report = TableFetchReport {
            requested: 2,
            outcomes: vec![
                TableFetchOutcome::Succeeded(TableFetchSuccess {
                    url: "https://example.com/ok".to_string(),
                    name: "OK".to_string(),
                    symbol: "★".to_string(),
                    entries: 1,
                    courses: 0,
                }),
                TableFetchOutcome::Failed(TableFetchFailure {
                    url: "https://example.com/no".to_string(),
                    error: "offline".to_string(),
                }),
            ],
        };

        assert_eq!(report.succeeded_count(), 1);
        assert_eq!(report.failed_count(), 1);
    }

    #[tokio::test]
    async fn app_table_download_keeps_urls_queued_while_maintenance_is_paused() {
        let (_maintenance_tx, maintenance_rx) = tokio::sync::watch::channel(false);
        let mut outcome_count = 0;

        let result = download_table_urls_with_progress(
            vec![
                "https://example.invalid/a.json".to_string(),
                "https://example.invalid/a.json".to_string(),
                "https://example.invalid/b.json".to_string(),
            ],
            maintenance_rx,
            |_| outcome_count += 1,
        )
        .await
        .unwrap();

        assert_eq!(result.requested, 2);
        assert_eq!(
            result.remaining_urls,
            vec![
                "https://example.invalid/a.json".to_string(),
                "https://example.invalid/b.json".to_string(),
            ]
        );
        assert_eq!(outcome_count, 0);
    }

    #[tokio::test]
    async fn pending_table_fetches_limits_concurrent_network_requests() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let urls = (0..DIFFICULTY_TABLE_FETCH_CONCURRENCY * 2)
            .map(|index| format!("https://example.com/{index}"))
            .collect();
        let mut pending = pending_table_fetches(urls, {
            let active = Arc::clone(&active);
            let max_active = Arc::clone(&max_active);
            move |_url| {
                let active = Arc::clone(&active);
                let max_active = Arc::clone(&max_active);
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    max_active.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Err(anyhow::anyhow!("test fetch failure"))
                }
            }
        });

        while pending.next().await.is_some() {}

        assert!(max_active.load(Ordering::SeqCst) > 1);
        assert!(max_active.load(Ordering::SeqCst) <= DIFFICULTY_TABLE_FETCH_CONCURRENCY);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    fn spawn_table_server(
        listener: tokio::net::TcpListener,
        base_url: String,
    ) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut request = [0_u8; 2048];
                let Ok(read) = stream.read(&mut request).await else {
                    continue;
                };
                let request = String::from_utf8_lossy(&request[..read]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, content_type, body) = match path {
                    "/tables.json" => (
                        "200 OK",
                        "application/json",
                        format!(
                            r#"[
                                {{"name":"Alpha","symbol":"a","url":"{base_url}/table-a.html","tag1":"SP","tag2":"General","tag_order":"1"}},
                                {{"name":"Beta","symbol":"b","url":"{base_url}/table-b.html","tag1":"SP","tag2":"Personal","tag_order":"1"}}
                            ]"#
                        ),
                    ),
                    "/table-a.html" => (
                        "200 OK",
                        "text/html",
                        r#"<html><head><meta name="bmstable" content="header.json"></head></html>"#
                            .to_string(),
                    ),
                    "/header.json" => (
                        "200 OK",
                        "application/json",
                        r#"{"name":"Alpha","symbol":"a","data_url":"data.json","level_order":["1"]}"#
                            .to_string(),
                    ),
                    "/data.json" => (
                        "200 OK",
                        "application/json",
                        r#"[{"level":"1","md5":"0123456789abcdef0123456789abcdef","title":"Chart"}]"#
                            .to_string(),
                    ),
                    _ => ("404 Not Found", "text/plain", String::new()),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        })
    }

    fn test_table_import_paths(name: &str) -> (crate::test_dir::TestDir, AppPaths) {
        let dir = crate::test_dir::TestDir::new(name);
        let root = dir.as_ref();
        let paths = AppPaths::from_dirs(
            root.join("resources"),
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        (dir, paths)
    }

    #[tokio::test]
    async fn table_import_preview_does_not_modify_config_or_library() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let server = spawn_table_server(listener, base_url.clone());
        let (_dir, paths) = test_table_import_paths("table-import-preview");

        run_table_command_with_paths(
            TableCommand::Import(TableImportOptions {
                url: format!("{base_url}/tables.json"),
                tag1: Some("SP".to_string()),
                tag2: Some("General".to_string()),
                search: None,
                all: false,
                apply: false,
            }),
            &paths,
        )
        .await?;

        assert!(!paths.config_toml.exists());
        assert!(!paths.library_db.exists());
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn table_import_apply_adds_matched_url_and_skips_repeats() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let server = spawn_table_server(listener, base_url.clone());
        let (_dir, paths) = test_table_import_paths("table-import-apply");
        let table_url = format!("{base_url}/table-a.html");
        let options = TableImportOptions {
            url: format!("{base_url}/tables.json"),
            tag1: Some("SP".to_string()),
            tag2: Some("General".to_string()),
            search: None,
            all: false,
            apply: true,
        };

        run_table_command_with_paths(TableCommand::Import(options.clone()), &paths).await?;

        let config = load_app_config(&paths.config_toml)?;
        assert_eq!(
            config.tables.sources.iter().filter(|source| source.url == table_url).count(),
            1
        );
        assert!(!config.tables.sources.iter().any(|source| source.url.ends_with("/table-b.html")));
        let added_source =
            config.tables.sources.iter().find(|source| source.url == table_url).unwrap();
        assert!(added_source.enabled);
        let library_db = LibraryDatabase::open(&paths.library_db)?;
        let tables = library_db.list_difficulty_tables()?;
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "Alpha");

        run_table_command_with_paths(TableCommand::Import(options), &paths).await?;
        let config = load_app_config(&paths.config_toml)?;
        assert_eq!(
            config.tables.sources.iter().filter(|source| source.url == table_url).count(),
            1
        );
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn table_import_apply_without_filters_or_all_is_rejected_before_network() {
        let (_dir, paths) = test_table_import_paths("table-import-reject");
        let result = run_table_command_with_paths(
            TableCommand::Import(TableImportOptions {
                url: "http://127.0.0.1:9/tables.json".to_string(),
                tag1: None,
                tag2: None,
                search: None,
                all: false,
                apply: true,
            }),
            &paths,
        )
        .await;
        assert!(result.is_err());
    }
}
