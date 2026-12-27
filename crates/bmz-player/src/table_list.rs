use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::app_config::DifficultyTableSource;
use crate::difficulty_table::{TableResponseLimit, TableUrlSet, table_url_key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableListEntry {
    pub(crate) name: String,
    pub(crate) symbol: String,
    pub(crate) url: String,
    pub(crate) comment: String,
    pub(crate) tag1: Option<String>,
    pub(crate) tag2: Option<String>,
    pub(crate) tag_order: Option<i64>,
}

impl TableListEntry {
    /// The table is served without transport encryption.
    pub(crate) fn is_plain_http(&self) -> bool {
        self.url.starts_with("http://")
    }

    pub(crate) fn tag1_or<'a>(&'a self, untagged: &'a str) -> &'a str {
        self.tag1.as_deref().unwrap_or(untagged)
    }

    pub(crate) fn tag2_or<'a>(&'a self, untagged: &'a str) -> &'a str {
        self.tag2.as_deref().unwrap_or(untagged)
    }
}

/// A parsed table list. A row without `name`, `symbol` or an `http` or `https`
/// `url` is counted in `skipped` instead of failing the list: one broken row of
/// a third-party list must not hide every other table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TableListFetch {
    pub(crate) entries: Vec<TableListEntry>,
    pub(crate) skipped: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TableListFilter {
    pub(crate) tag1: Option<String>,
    pub(crate) tag2: Option<String>,
    pub(crate) search: Option<String>,
}

impl TableListFilter {
    pub(crate) fn is_empty(&self) -> bool {
        self.tag1.as_deref().is_none_or(|value| value.trim().is_empty())
            && self.tag2.as_deref().is_none_or(|value| value.trim().is_empty())
            && self.search.as_deref().is_none_or(|value| value.trim().is_empty())
    }

    pub(crate) fn matches(&self, entry: &TableListEntry) -> bool {
        matches_tag(self.tag1.as_deref(), entry.tag1.as_deref())
            && matches_tag(self.tag2.as_deref(), entry.tag2.as_deref())
            && matches_search(self.search.as_deref(), entry)
    }
}

pub(crate) fn filter_table_list_entries<'a>(
    entries: &'a [TableListEntry],
    filter: &TableListFilter,
) -> Vec<&'a TableListEntry> {
    entries.iter().filter(|entry| filter.matches(entry)).collect()
}

pub(crate) fn compare_table_list_entries(
    left: &TableListEntry,
    right: &TableListEntry,
) -> std::cmp::Ordering {
    let order = |entry: &TableListEntry| entry.tag_order.unwrap_or(i64::MAX);
    order(left)
        .cmp(&order(right))
        .then_with(|| left.tag1.as_deref().unwrap_or("").cmp(right.tag1.as_deref().unwrap_or("")))
        .then_with(|| left.tag2.as_deref().unwrap_or("").cmp(right.tag2.as_deref().unwrap_or("")))
        .then_with(|| left.name.cmp(&right.name))
        .then_with(|| left.url.cmp(&right.url))
}

/// Appends the selected entries that are not configured yet, in the order of
/// their first appearance, and returns their URLs. One row is added per table:
/// when both the http and the https row of a table are selected, the https row
/// is the one added.
pub(crate) fn append_table_list_sources<'a>(
    selected: impl IntoIterator<Item = &'a TableListEntry>,
    sources: &mut Vec<DifficultyTableSource>,
) -> Vec<String> {
    let configured = TableUrlSet::new(sources.iter().map(|source| source.url.as_str()));
    let mut chosen: Vec<&TableListEntry> = Vec::new();
    let mut first_of: HashMap<String, usize> = HashMap::new();
    for entry in selected {
        if configured.contains(&entry.url) {
            continue;
        }
        // A URL that does not parse is keyed by itself, apart from parsed keys.
        let key = table_url_key(&entry.url).unwrap_or_else(|| format!("raw:{}", entry.url));
        match first_of.get(&key) {
            Some(&index) => {
                if is_https(&entry.url) && !is_https(&chosen[index].url) {
                    chosen[index] = entry;
                }
            }
            None => {
                first_of.insert(key, chosen.len());
                chosen.push(entry);
            }
        }
    }
    let mut added = Vec::new();
    for entry in chosen {
        sources.push(DifficultyTableSource { url: entry.url.clone(), enabled: true });
        added.push(entry.url.clone());
    }
    added
}

fn is_https(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|parsed| parsed.scheme() == "https")
}

pub(crate) fn parse_table_list(json: &str) -> Result<TableListFetch> {
    let text = crate::difficulty_table::strip_bom(json);
    let rows: Vec<serde_json::Value> = serde_json::from_str(text)
        .or_else(|first_error| {
            let cleaned: String = text.chars().filter(|ch| !ch.is_control()).collect();
            if cleaned == text {
                return Err(first_error);
            }
            serde_json::from_str(&cleaned)
        })
        .context("invalid difficulty table list JSON")?;
    let mut fetch = TableListFetch::default();
    for row in rows {
        let entry = serde_json::from_value::<TableListRow>(row)
            .map_err(anyhow::Error::from)
            .and_then(|row| table_list_entry(&row));
        match entry {
            Ok(entry) => fetch.entries.push(entry),
            Err(_) => fetch.skipped += 1,
        }
    }
    if fetch.entries.is_empty() && fetch.skipped > 0 {
        bail!(
            "difficulty table list has no valid entries ({} invalid rows ignored)",
            fetch.skipped
        );
    }
    Ok(fetch)
}

/// One row of a BeMusicSeeker table list. Only `name`, `symbol` and `url` are
/// required; hosts add their own fields, which stay in `extra`.
#[derive(Debug, Clone, Deserialize)]
struct TableListRow {
    name: String,
    symbol: String,
    /// Converted with `reqwest::Url` afterwards, so a relative or otherwise
    /// invalid URL fails this row alone. Only `http` and `https` are kept: the
    /// table client cannot fetch anything else.
    url: String,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

fn table_list_entry(row: &TableListRow) -> Result<TableListEntry> {
    let url = reqwest::Url::parse(&row.url).context("invalid table URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("unsupported table URL scheme: {}", url.scheme());
    }
    Ok(TableListEntry {
        name: row.name.trim().to_owned(),
        symbol: row.symbol.trim().to_owned(),
        url: url.as_str().to_owned(),
        comment: extra_string(&row.extra, "comment").unwrap_or_default(),
        tag1: extra_string(&row.extra, "tag1"),
        tag2: extra_string(&row.extra, "tag2"),
        tag_order: extra_i64(&row.extra, "tag_order"),
    })
}

fn extra_string(extra: &BTreeMap<String, serde_json::Value>, key: &str) -> Option<String> {
    extra
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn extra_i64(extra: &BTreeMap<String, serde_json::Value>, key: &str) -> Option<i64> {
    match extra.get(key)? {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
}

fn matches_tag(filter: Option<&str>, value: Option<&str>) -> bool {
    let Some(filter) = filter.map(str::trim).filter(|value| !value.is_empty()) else {
        return true;
    };
    value.is_some_and(|value| value.trim().to_lowercase() == filter.to_lowercase())
}

fn matches_search(search: Option<&str>, entry: &TableListEntry) -> bool {
    let Some(search) = search.map(str::trim).filter(|value| !value.is_empty()) else {
        return true;
    };
    let needle = search.to_lowercase();
    [&entry.name, &entry.symbol, &entry.comment]
        .into_iter()
        .any(|value| value.to_lowercase().contains(&needle))
}

/// The list is one small JSON document (the largest preset is about 340 KB).
/// Both bounds keep a stalled or hostile list host from holding the picker.
const TABLE_LIST_TIMEOUT: Duration = Duration::from_secs(30);
const TABLE_LIST_MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

pub(crate) async fn fetch_table_list_with_client(
    client: &reqwest::Client,
    url: &str,
) -> Result<TableListFetch> {
    fetch_table_list_limited(
        client,
        url,
        TableResponseLimit {
            timeout: TABLE_LIST_TIMEOUT,
            max_body_bytes: TABLE_LIST_MAX_BODY_BYTES,
        },
    )
    .await
}

async fn fetch_table_list_limited(
    client: &reqwest::Client,
    url: &str,
    limit: TableResponseLimit,
) -> Result<TableListFetch> {
    let response =
        crate::difficulty_table::fetch_table_response_within(client, url, "table list", limit)
            .await?;
    parse_table_list(response.body())
        .with_context(|| format!("difficulty table list from {url}: {}", response.diagnostic()))
}

pub(crate) async fn fetch_table_list(url: &str) -> Result<TableListFetch> {
    let client = crate::difficulty_table::build_difficulty_table_client()?;
    fetch_table_list_with_client(&client, url).await
}

#[cfg(test)]
async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 1024];
        let _ = stream.read(&mut request).await.unwrap();
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    (format!("http://{address}/tables.json"), task)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_table_list_reads_the_list_fields_and_ignores_others() {
        let json = r#"[
            {
                "name": "Stella",
                "symbol": "st",
                "url": "https://example.com/table/",
                "comment": "Main table",
                "date": "",
                "state": "",
                "tag1": "SP",
                "tag2": "General",
                "tag_order": "1"
            },
            {
                "name": "Event",
                "symbol": "≠",
                "url": "https://example.com/event/",
                "comment": "",
                "tag1": "EVENT",
                "tag2": "BMS Event",
                "tag_order": 91,
                "url_from": "http://example.com/event/table.html"
            }
        ]"#;

        let fetch = parse_table_list(json).expect("table list should parse");
        assert_eq!(fetch.skipped, 0);
        let entries = fetch.entries;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Stella");
        assert_eq!(entries[0].symbol, "st");
        assert_eq!(entries[0].url, "https://example.com/table/");
        assert_eq!(entries[0].comment, "Main table");
        assert_eq!(entries[0].tag1.as_deref(), Some("SP"));
        assert_eq!(entries[0].tag2.as_deref(), Some("General"));
        assert_eq!(entries[0].tag_order, Some(1));
        // Fields the list format does not define are dropped.
        assert_eq!(entries[1].name, "Event");
        assert_eq!(entries[1].comment, "");

        assert_eq!(entries[1].tag_order, Some(91));
    }

    #[test]
    fn parse_table_list_skips_invalid_rows_and_rejects_a_list_without_valid_entries() {
        let json = r#"[
            {"name":"Good A","symbol":"ga","url":"https://example.com/a/","tag1":"SP","tag2":"General"},
            {"name":"No symbol","url":"https://example.com/b/"},
            {"name":"Relative URL","symbol":"c","url":"table.html"},
            "not a table",
            {"name":"Good E","symbol":"ge","url":"https://example.com/e/"}
        ]"#;

        let fetch = parse_table_list(json).expect("valid rows must survive");

        assert_eq!(fetch.skipped, 3);
        let names: Vec<_> = fetch.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Good A", "Good E"]);
        assert_eq!(fetch.entries[0].tag1.as_deref(), Some("SP"));

        let error = parse_table_list(r#"[{"name":"No symbol","url":"https://example.com/b/"}]"#)
            .expect_err("a list without valid rows is an error")
            .to_string();
        assert!(error.contains("no valid entries"), "{error}");
        assert!(error.contains("1 invalid rows"), "{error}");
    }

    #[test]
    fn parse_table_list_skips_rows_whose_url_is_not_http_or_https() {
        let json = r#"[
            {"name":"FTP","symbol":"f","url":"ftp://example.org/test"},
            {"name":"File","symbol":"x","url":"file:///C:/table.html"},
            {"name":"Script","symbol":"j","url":"javascript:alert(1)"},
            {"name":"Web","symbol":"w","url":"https://example.com/w/"}
        ]"#;

        let fetch = parse_table_list(json).expect("the one web row must survive");

        assert_eq!(fetch.skipped, 3);
        assert_eq!(fetch.entries.len(), 1);
        assert_eq!(fetch.entries[0].name, "Web");
    }

    #[test]
    fn plain_http_is_detected_from_the_normalized_url() {
        let json = r#"[
            {"name":"Plain","symbol":"p","url":"HTTP://example.com/a/"},
            {"name":"Secure","symbol":"s","url":"https://example.com/b/"}
        ]"#;

        let entries = parse_table_list(json).unwrap().entries;

        assert!(entries[0].is_plain_http());
        assert!(!entries[1].is_plain_http());
    }

    #[test]
    fn parse_table_list_accepts_bom_and_stray_control_characters() {
        let json = "\u{feff}[\n\u{1}{\"name\":\"Test\",\"symbol\":\"t\",\"url\":\"https://example.com/\"}\n]";

        let fetch = parse_table_list(json).expect("lenient parse should succeed");

        assert_eq!(fetch.skipped, 0);
        assert_eq!(fetch.entries.len(), 1);
        assert_eq!(fetch.entries[0].name, "Test");
        assert_eq!(fetch.entries[0].tag1, None);
    }

    #[test]
    fn filter_matches_tags_and_search_case_insensitively_with_and() {
        let entries = vec![
            TableListEntry {
                name: "Stella".to_owned(),
                symbol: "st".to_owned(),
                url: "https://example.com/stella/".to_owned(),
                comment: "Main table".to_owned(),
                tag1: Some("SP".to_owned()),
                tag2: Some("General".to_owned()),
                tag_order: Some(1),
            },
            TableListEntry {
                name: "Event".to_owned(),
                symbol: "ev".to_owned(),
                url: "https://example.com/event/".to_owned(),
                comment: "Event table".to_owned(),
                tag1: Some("EVENT".to_owned()),
                tag2: Some("BMS Event".to_owned()),
                tag_order: Some(2),
            },
        ];

        let by_tag = TableListFilter {
            tag1: Some("sp".to_owned()),
            tag2: Some("general".to_owned()),
            search: None,
        };
        assert_eq!(filter_table_list_entries(&entries, &by_tag).len(), 1);
        assert_eq!(filter_table_list_entries(&entries, &by_tag)[0].name, "Stella");

        let by_search = TableListFilter {
            tag1: Some("SP".to_owned()),
            tag2: None,
            search: Some("MAIN".to_owned()),
        };
        assert_eq!(filter_table_list_entries(&entries, &by_search).len(), 1);

        let by_symbol = TableListFilter { tag1: None, tag2: None, search: Some("ev".to_owned()) };
        assert_eq!(filter_table_list_entries(&entries, &by_symbol)[0].name, "Event");

        let no_match = TableListFilter {
            tag1: Some("SP".to_owned()),
            tag2: Some("Event".to_owned()),
            search: None,
        };
        assert!(filter_table_list_entries(&entries, &no_match).is_empty());
        assert!(TableListFilter::default().is_empty());
    }

    #[test]
    fn append_table_list_sources_skips_configured_urls_including_disabled() {
        let entries = [
            TableListEntry {
                name: "One".to_owned(),
                symbol: "1".to_owned(),
                url: "https://example.com/one/".to_owned(),
                comment: String::new(),
                tag1: None,
                tag2: None,
                tag_order: None,
            },
            TableListEntry {
                name: "Two".to_owned(),
                symbol: "2".to_owned(),
                url: "https://example.com/two/".to_owned(),
                comment: String::new(),
                tag1: Some("SP".to_owned()),
                tag2: Some("General".to_owned()),
                tag_order: None,
            },
            TableListEntry {
                name: "Three".to_owned(),
                symbol: "3".to_owned(),
                url: "https://example.com/three/".to_owned(),
                comment: String::new(),
                tag1: None,
                tag2: None,
                tag_order: None,
            },
        ];
        let mut sources = vec![DifficultyTableSource {
            url: "https://example.com/one/".to_owned(),
            enabled: false,
        }];
        let added = append_table_list_sources([&entries[0], &entries[1]], &mut sources);

        assert_eq!(added, vec!["https://example.com/two/".to_owned()]);
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].url, "https://example.com/two/");
        assert!(sources[1].enabled);
    }

    #[test]
    fn append_table_list_sources_skips_a_url_that_differs_only_by_normalization() {
        let mut sources =
            vec![DifficultyTableSource { url: "https://example.com".to_owned(), enabled: false }];
        let entry = TableListEntry {
            name: "Same".to_owned(),
            symbol: "s".to_owned(),
            url: "https://example.com/".to_owned(),
            comment: String::new(),
            tag1: Some("SP".to_owned()),
            tag2: None,
            tag_order: None,
        };

        let added = append_table_list_sources([&entry], &mut sources);

        assert!(added.is_empty());
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].url, "https://example.com");
    }

    #[test]
    fn append_table_list_sources_skips_a_url_that_differs_only_by_scheme() {
        let mut sources = vec![DifficultyTableSource {
            url: "https://rattoto10.jounin.jp/table.html".to_owned(),
            enabled: true,
        }];
        let entry = TableListEntry {
            name: "rattoto10".to_owned(),
            symbol: "rt".to_owned(),
            url: "http://rattoto10.jounin.jp/table.html".to_owned(),
            comment: String::new(),
            tag1: Some("SP".to_owned()),
            tag2: Some("General".to_owned()),
            tag_order: None,
        };

        let added = append_table_list_sources([&entry], &mut sources);

        assert!(added.is_empty());
        assert_eq!(sources.len(), 1);
        // The configured URL stays as it was typed.
        assert_eq!(sources[0].url, "https://rattoto10.jounin.jp/table.html");
    }

    #[test]
    fn append_table_list_sources_adds_a_url_shared_by_selected_rows_once() {
        let row = |name: &str, tag1: &str, tag2: &str| TableListEntry {
            name: name.to_owned(),
            symbol: String::new(),
            url: "https://example.com/same/".to_owned(),
            comment: String::new(),
            tag1: Some(tag1.to_owned()),
            tag2: Some(tag2.to_owned()),
            tag_order: None,
        };
        let first = row("First", "SP", "General");
        let second = row("Second", "DP", "Personal");
        let mut sources = Vec::new();

        let added = append_table_list_sources([&first, &second], &mut sources);

        assert_eq!(added, ["https://example.com/same/"]);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].url, "https://example.com/same/");
    }

    #[test]
    fn append_table_list_sources_prefers_https_when_both_variants_are_selected() {
        let row = |url: &str| TableListEntry {
            name: url.to_owned(),
            symbol: String::new(),
            url: url.to_owned(),
            comment: String::new(),
            tag1: None,
            tag2: None,
            tag_order: None,
        };
        let http_first = row("http://example.com/same/");
        let https_second = row("https://example.com/same/");
        let http_only = row("http://example.com/other/");
        let mut sources = Vec::new();

        let added =
            append_table_list_sources([&http_first, &https_second, &http_only], &mut sources);

        assert_eq!(added, ["https://example.com/same/", "http://example.com/other/"]);
        assert_eq!(sources.len(), 2);

        // An existing http registration stays, and an http-only selection is still added.
        let mut sources = vec![DifficultyTableSource {
            url: "http://example.com/same/".to_owned(),
            enabled: true,
        }];
        let added = append_table_list_sources([&https_second, &http_only], &mut sources);

        assert_eq!(added, ["http://example.com/other/"]);
        assert_eq!(sources[0].url, "http://example.com/same/");
    }

    #[test]
    fn compare_table_list_entries_sorts_by_tag_order_then_tags_then_name() {
        let entry = |name: &str, tag1: Option<&str>, tag2: Option<&str>, order: Option<i64>| {
            TableListEntry {
                name: name.to_owned(),
                symbol: String::new(),
                url: format!("https://example.com/{name}/"),
                comment: String::new(),
                tag1: tag1.map(ToOwned::to_owned),
                tag2: tag2.map(ToOwned::to_owned),
                tag_order: order,
            }
        };
        let mut entries = [
            entry("Zeta", Some("SP"), Some("Personal"), Some(2)),
            entry("Beta", Some("SP"), Some("General"), Some(1)),
            entry("Alpha", Some("SP"), Some("General"), Some(1)),
            entry("NoOrder", None, None, None),
        ];
        entries.sort_by(compare_table_list_entries);
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Beta", "Zeta", "NoOrder"]);
    }

    #[tokio::test]
    async fn fetch_table_list_parses_http_json_response() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await.unwrap();
            let body = r#"[{"name":"Test","symbol":"t","url":"https://example.com/table/"}]"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let client = crate::difficulty_table::build_difficulty_table_client().unwrap();
        let fetch = fetch_table_list_with_client(&client, &format!("http://{address}/tables.json"))
            .await
            .unwrap();
        server.await.unwrap();

        assert_eq!(fetch.skipped, 0);
        assert_eq!(fetch.entries.len(), 1);
        assert_eq!(fetch.entries[0].name, "Test");
    }

    #[tokio::test]
    async fn fetch_table_list_rejects_a_body_over_the_limit() {
        use crate::difficulty_table::TableResponseLimit;

        let client = crate::difficulty_table::build_difficulty_table_client().unwrap();
        let body = "x".repeat(5000);
        // With and without a declared length, so the cap holds while reading too.
        for headers in [format!("content-length: {}\r\n", body.len()), String::new()] {
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n{headers}connection: close\r\n\r\n{body}"
            );
            let (url, server) = serve_once(response).await;

            let error = fetch_table_list_limited(
                &client,
                &url,
                TableResponseLimit { timeout: Duration::from_secs(5), max_body_bytes: 1024 },
            )
            .await
            .unwrap_err()
            .to_string();
            server.await.unwrap();

            assert!(error.contains("exceeds 1024 bytes"), "{error}");
        }
    }

    #[tokio::test]
    async fn fetch_table_list_times_out_when_the_host_stalls() {
        use crate::difficulty_table::TableResponseLimit;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let client = crate::difficulty_table::build_difficulty_table_client().unwrap();

        let error = fetch_table_list_limited(
            &client,
            &format!("http://{address}/tables.json"),
            TableResponseLimit { timeout: Duration::from_millis(200), max_body_bytes: 4096 },
        )
        .await
        .unwrap_err()
        .to_string();
        server.abort();

        assert!(error.contains("timed out"), "{error}");
    }

    #[tokio::test]
    async fn fetch_table_list_times_out_when_the_body_keeps_trickling() {
        use crate::difficulty_table::TableResponseLimit;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await.unwrap();
            // No length, then a byte every 100 ms: each one arrives well inside
            // a 250 ms limit, so only a budget shared by the whole body ends it.
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if stream.write_all(b" ").await.is_err() {
                    break;
                }
            }
        });
        let client = crate::difficulty_table::build_difficulty_table_client().unwrap();
        let url = format!("http://{address}/tables.json");
        let fetch = fetch_table_list_limited(
            &client,
            &url,
            TableResponseLimit { timeout: Duration::from_millis(250), max_body_bytes: 4096 },
        );

        let error = tokio::time::timeout(Duration::from_secs(5), fetch)
            .await
            .expect("the time budget must end the fetch")
            .unwrap_err()
            .to_string();
        server.abort();

        assert!(error.contains("response read timed out after 250ms"), "{error}");
        assert!(error.contains("status=200"), "{error}");
    }
}
