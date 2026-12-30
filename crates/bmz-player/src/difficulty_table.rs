use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use bmz_core::course::CourseDefinition;
use serde::Deserialize;

pub struct FetchedDifficultyTable {
    pub source_url: String,
    pub head_url: String,
    pub name: String,
    pub symbol: String,
    pub level_order: Vec<String>,
    pub entries: Vec<FetchedTableEntry>,
    /// Courses embedded in the table header JSON.
    pub courses: Vec<CourseDefinition>,
    pub fetched_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct FetchedTableEntry {
    pub level: String,
    /// Normalized key mode (for example `7K` or `24K`), if published by the table.
    pub mode: Option<String>,
    pub md5: String,
    pub sha256: String,
    pub title: String,
    pub artist: String,
    pub comment: String,
    pub url: String,
    pub append_url: String,
    pub ipfs: String,
    pub append_ipfs: String,
    pub org_md5: Vec<String>,
}

#[derive(Deserialize)]
struct HeaderJson {
    name: String,
    symbol: String,
    #[serde(default, deserialize_with = "deserialize_table_mode")]
    mode: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    data_url: DataUrl,
    /// Per-data-file level remapping used when multiple tables are merged.
    #[serde(default)]
    data_rule: Vec<HashMap<String, String>>,
    #[serde(default, deserialize_with = "deserialize_level_order")]
    level_order: Vec<String>,
    /// Embedded course definitions in beatoraja table format.
    /// Kept as raw JSON because both one- and two-dimensional arrays are used.
    #[serde(default)]
    course: Option<serde_json::Value>,
    /// Legacy jbmstable-parser course field. Entries implicitly use
    /// grade_mirror and gauge_lr2 constraints.
    #[serde(default)]
    grade: Option<serde_json::Value>,
}

fn deserialize_parent_hashes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let items = match &value {
        serde_json::Value::Array(items) => items.as_slice(),
        _ => std::slice::from_ref(&value),
    };
    let mut hashes: Vec<_> = items
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter_map(|s| crate::storage::common::hex_to_hash::<16>(s.trim()).ok())
        .map(|h| crate::storage::common::hash_to_hex(&h))
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    Ok(hashes)
}

fn deserialize_table_mode<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    // Match bms.model.Mode's exact hints. Both Pop'n hints share its 9K filter.
    let mode = match value.as_str() {
        Some("beat-5k") => "5K",
        Some("beat-7k") => "7K",
        Some("beat-10k") => "10K",
        Some("beat-14k") => "14K",
        Some("popn-5k" | "popn-9k") => "9K",
        Some("keyboard-24k") => "24K",
        Some("keyboard-24k-double") => "48K",
        _ => return Ok(None),
    };
    Ok(Some(mode.to_owned()))
}

/// Deserializes `level_order`, tolerating entries that are numbers or strings.
///
/// Some tables (e.g. genocide insane) write `level_order` as a mix of integers
/// and strings, e.g. `[1, 2, ..., "???"]`.
fn deserialize_level_order<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values: Vec<serde_json::Value> = Vec::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|v| match v {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect())
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum DataUrl {
    #[default]
    None,
    Single(String),
    Multiple(Vec<String>),
}

impl DataUrl {
    fn into_vec(self) -> Vec<String> {
        match self {
            DataUrl::None => vec![],
            DataUrl::Single(s) => vec![s],
            DataUrl::Multiple(v) => v,
        }
    }
}

#[derive(Deserialize)]
struct DataEntry {
    level: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_table_mode")]
    mode: Option<String>,
    #[serde(default)]
    md5: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    comment: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(
        default,
        alias = "appendUrl",
        alias = "appendURL",
        alias = "append_url",
        alias = "urlDiff",
        alias = "url_diff"
    )]
    appendurl: Option<String>,
    #[serde(default)]
    ipfs: Option<String>,
    #[serde(
        default,
        alias = "appendIpfs",
        alias = "append_ipfs",
        alias = "ipfsDiff",
        alias = "ipfs_diff"
    )]
    appendipfs: Option<String>,
    #[serde(default, deserialize_with = "deserialize_parent_hashes")]
    org_md5: Vec<String>,
}

/// Fetches and parses a BMS difficulty table.
///
/// `source_url` can be either the HTML page containing
/// `<meta name="bmstable" content="...">` or a direct header JSON URL.
pub async fn fetch_difficulty_table(
    source_url: &str,
    fetched_at: i64,
) -> Result<FetchedDifficultyTable> {
    let client = build_difficulty_table_client()?;
    fetch_difficulty_table_with_client(&client, source_url, fetched_at).await
}

/// Creates the HTTP client shared by a batch of difficulty-table fetches.
///
/// Sharing one client keeps the connection pool available to every source in
/// the batch instead of creating a separate pool for each table.
pub(crate) fn build_difficulty_table_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().user_agent("bmz-player/0.1").build()?)
}

pub(crate) const LN_HEADER_URL: &str =
    "https://bmz-player.hyrorre.workers.dev/table/ln_header.json";

// Saved table selections, courses and library entries use the original URL as their key.
fn json_header_url(source_url: &str) -> &str {
    match source_url {
        "https://mocha-repository.info/table/ln_header.json" => LN_HEADER_URL,
        _ => source_url,
    }
}

/// Whether `url` names a JSON header by its path. The suffix is read from the
/// parsed path so a fragment or a query does not hide it, as in
/// `header.json#top` or `header.json?v=1`. A URL that does not parse is
/// tested as a whole.
fn is_json_header_url(url: &str) -> bool {
    match reqwest::Url::parse(url) {
        Ok(parsed) => has_json_suffix(parsed.path()),
        Err(_) => has_json_suffix(url),
    }
}

fn has_json_suffix(path: &str) -> bool {
    path.get(path.len().saturating_sub(5)..).is_some_and(|tail| tail.eq_ignore_ascii_case(".json"))
}

/// Fetches and parses one difficulty table with an existing HTTP client.
///
/// The caller can run multiple independent sources concurrently while keeping
/// the per-table HTML → header → data-file dependency order intact.
pub(crate) async fn fetch_difficulty_table_with_client(
    client: &reqwest::Client,
    source_url: &str,
    fetched_at: i64,
) -> Result<FetchedDifficultyTable> {
    let (head_url, header) = if is_json_header_url(source_url) {
        let head_url = json_header_url(source_url).to_string();
        let response = fetch_table_response(client, &head_url, "header").await?;
        let header = response.parse_json()?;
        (head_url, header)
    } else {
        let response = fetch_table_response(client, source_url, "HTML").await?;
        // A non-`.json` path can still return a header directly, as in
        // `/dir/get?file=header.json`; only fall back to HTML when it is not.
        match response.parse_json() {
            Ok(header) => (source_url.to_string(), header),
            Err(_) => {
                let rel = find_bmstable_meta(&response.body).with_context(|| {
                    format!("no <meta name=\"bmstable\">: {}", response.diagnostic())
                })?;
                let head_url = resolve_url(source_url, &rel);
                let response = fetch_table_response(client, &head_url, "header").await?;
                let header = response.parse_json()?;
                (head_url, header)
            }
        }
    };

    let symbol = table_level_symbol(&header);

    let data_urls: Vec<String> =
        header.data_url.into_vec().into_iter().map(|u| resolve_url(&head_url, &u)).collect();

    if data_urls.is_empty() {
        bail!("difficulty table header has no data_url: {head_url}");
    }

    let mut entries = Vec::new();
    let mut level_order = header.level_order;

    for (data_index, data_url) in data_urls.iter().enumerate() {
        let response = fetch_table_response(client, data_url, "data").await?;
        let data: Vec<DataEntry> = response.parse_json()?;
        let data_rule = header.data_rule.get(data_index);

        for entry in data {
            let md5 = entry.md5.unwrap_or_default().to_lowercase();
            let sha256 = entry.sha256.unwrap_or_default().to_lowercase();
            if md5.len() < 24 && sha256.len() < 24 {
                continue;
            }
            let level = match entry.level {
                Some(serde_json::Value::String(s)) => s,
                Some(serde_json::Value::Number(n)) => n.to_string(),
                Some(_) | None => continue,
            };
            let Some(level) = map_merged_level(level, data_rule) else {
                continue;
            };
            if !level_order.contains(&level) {
                level_order.push(level.clone());
            }
            entries.push(FetchedTableEntry {
                level,
                mode: entry.mode.or_else(|| header.mode.clone()),
                md5,
                sha256,
                title: entry.title.unwrap_or_default(),
                artist: entry.artist.unwrap_or_default(),
                comment: entry.comment.unwrap_or_default(),
                url: trimmed_or_default(entry.url),
                append_url: trimmed_or_default(entry.appendurl),
                ipfs: trimmed_or_default(entry.ipfs),
                append_ipfs: trimmed_or_default(entry.appendipfs),
                org_md5: entry.org_md5,
            });
        }
    }

    let courses = match &header.course {
        Some(_) => parse_courses_from_header(source_url, &header.course),
        None => parse_legacy_grades_from_header(source_url, &header.grade),
    };
    Ok(FetchedDifficultyTable {
        source_url: source_url.to_string(),
        head_url,
        name: header.name,
        symbol,
        level_order,
        entries,
        courses,
        fetched_at,
    })
}

pub(crate) struct TableResponse {
    stage: &'static str,
    requested_url: String,
    final_url: String,
    status: reqwest::StatusCode,
    content_type: String,
    body: String,
}

impl TableResponse {
    pub(crate) fn body(&self) -> &str {
        &self.body
    }

    pub(crate) fn diagnostic(&self) -> String {
        let mut chars = self.body.chars();
        let mut preview: String = chars.by_ref().take(256).collect();
        if chars.next().is_some() {
            preview.push('…');
        }
        format!(
            "stage={} url={} final_url={} status={} content_type={:?} body_prefix={preview:?}",
            self.stage, self.requested_url, self.final_url, self.status, self.content_type,
        )
    }

    fn parse_json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_str(strip_bom(&self.body))
            .with_context(|| format!("invalid difficulty table JSON: {}", self.diagnostic()))
    }
}

pub(crate) async fn fetch_table_response(
    client: &reqwest::Client,
    url: &str,
    stage: &'static str,
) -> Result<TableResponse> {
    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("difficulty table request failed: stage={stage} url={url}"))?;
    let meta = TableResponseMeta::capture(&response, url, stage);
    let body = response
        .text()
        .await
        .with_context(|| format!("difficulty table response read failed: {}", meta.describe()))?;
    meta.finish(body)
}

/// [`fetch_table_response`] with one time budget for the whole request and a
/// hard cap on the body size. The body is read in chunks and decoded as UTF-8.
pub(crate) async fn fetch_table_response_within(
    client: &reqwest::Client,
    url: &str,
    stage: &'static str,
    limit: TableResponseLimit,
) -> Result<TableResponse> {
    // The timeout wraps the request and the whole body, so a host that keeps
    // sending cannot stretch the wait past the budget. `answered` outlives the
    // cancelled future and names the step that ran out of time.
    let mut answered = None;
    let fetched = tokio::time::timeout(limit.timeout, async {
        let response =
            client.get(url).send().await.with_context(|| {
                format!("difficulty table request failed: stage={stage} url={url}")
            })?;
        let meta = TableResponseMeta::capture(&response, url, stage);
        answered = Some(meta.describe());
        let exceeds = || {
            format!(
                "difficulty table response exceeds {} bytes: {}",
                limit.max_body_bytes,
                meta.describe()
            )
        };
        if response.content_length().is_some_and(|length| length > limit.max_body_bytes as u64) {
            bail!("{}", exceeds());
        }
        let mut response = response;
        let mut body = Vec::new();
        loop {
            let chunk = response.chunk().await.with_context(|| {
                format!("difficulty table response read failed: {}", meta.describe())
            })?;
            match chunk {
                Some(bytes) => {
                    if body.len() + bytes.len() > limit.max_body_bytes {
                        bail!("{}", exceeds());
                    }
                    body.extend_from_slice(&bytes);
                }
                None => break,
            }
        }
        meta.finish(String::from_utf8_lossy(&body).into_owned())
    })
    .await;
    fetched.unwrap_or_else(|_elapsed| {
        let (step, detail) = match &answered {
            // The request itself ran out of time, so there is nothing to describe.
            None => ("request", String::new()),
            Some(described) => ("response read", format!(": {described}")),
        };
        bail!(
            "difficulty table {step} timed out after {:?}: stage={stage} url={url}{detail}",
            limit.timeout
        )
    })
}

/// Bounds on one table document request: how long the whole request may take
/// and how large the body may be.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TableResponseLimit {
    pub timeout: Duration,
    pub max_body_bytes: usize,
}

/// How a table document was answered, before its body is read.
struct TableResponseMeta {
    stage: &'static str,
    requested_url: String,
    final_url: String,
    status: reqwest::StatusCode,
    content_type: String,
}

impl TableResponseMeta {
    fn capture(response: &reqwest::Response, url: &str, stage: &'static str) -> Self {
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("<missing>")
            .to_string();
        Self {
            stage,
            requested_url: url.to_string(),
            final_url: response.url().to_string(),
            status: response.status(),
            content_type,
        }
    }

    fn describe(&self) -> String {
        format!(
            "stage={} url={} final_url={} status={} content_type={:?}",
            self.stage, self.requested_url, self.final_url, self.status, self.content_type,
        )
    }

    /// Builds the response and rejects an error status, which only the body
    /// can explain.
    fn finish(self, body: String) -> Result<TableResponse> {
        let response = TableResponse {
            stage: self.stage,
            requested_url: self.requested_url,
            final_url: self.final_url,
            status: self.status,
            content_type: self.content_type,
            body,
        };
        if !response.status.is_success() {
            bail!("difficulty table HTTP error: {}", response.diagnostic());
        }
        Ok(response)
    }
}

fn table_level_symbol(header: &HeaderJson) -> String {
    header
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .unwrap_or(&header.symbol)
        .to_string()
}

fn map_merged_level(level: String, data_rule: Option<&HashMap<String, String>>) -> Option<String> {
    match data_rule.and_then(|rule| rule.get(&level)) {
        Some(mapped) if mapped.is_empty() => None,
        Some(mapped) => Some(mapped.clone()),
        None => Some(level),
    }
}

fn trimmed_or_default(value: Option<String>) -> String {
    value.map(|value| value.trim().to_string()).unwrap_or_default()
}

fn parse_courses_from_header(
    source_url: &str,
    course_json: &Option<serde_json::Value>,
) -> Vec<CourseDefinition> {
    let Some(value) = course_json else {
        return Vec::new();
    };

    parse_course_values(source_url, flatten_course_values(value), false)
}

fn parse_legacy_grades_from_header(
    source_url: &str,
    grade_json: &Option<serde_json::Value>,
) -> Vec<CourseDefinition> {
    let Some(value) = grade_json else {
        return Vec::new();
    };

    parse_course_values(source_url, flatten_course_values(value), true)
}

fn flatten_course_values(value: &serde_json::Value) -> Vec<serde_json::Value> {
    // Some tables (e.g. Stella) wrap the courses in an extra outer array: [[c1, c2, ...]]
    // Flatten one level to match jbmstable-parser's Course[][] handling.
    match value {
        serde_json::Value::Array(outer) => {
            let all_inner_arrays = outer.iter().all(|v| v.is_array());
            if all_inner_arrays {
                // Flatten [[c1, c2], [c3, c4]] → [c1, c2, c3, c4]
                outer.iter().flat_map(|v| v.as_array().cloned().unwrap_or_default()).collect()
            } else {
                outer.clone()
            }
        }
        other => vec![other.clone()],
    }
}

fn parse_course_values(
    source_url: &str,
    values: Vec<serde_json::Value>,
    legacy_grade: bool,
) -> Vec<CourseDefinition> {
    let source = format!("table:{source_url}");
    values
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut value)| {
            let name = value
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("No Course Title")
                .to_string();
            if legacy_grade && let Some(object) = value.as_object_mut() {
                object.insert(
                    "constraint".to_string(),
                    serde_json::json!(["grade_mirror", "gauge_lr2"]),
                );
            }
            match crate::course::parse_beatoraja_course_value(&source, index, value) {
                Ok(course) => Some(course),
                Err(err) => {
                    tracing::warn!(
                        %err,
                        %source_url,
                        course_index = index,
                        course_name = %name,
                        "failed to parse course from difficulty table header"
                    );
                    None
                }
            }
        })
        .collect()
}

/// Test-visible wrapper for `parse_courses_from_header`.
#[cfg(test)]
pub fn parse_courses_from_header_for_test(
    source_url: &str,
    course_json: &Option<serde_json::Value>,
) -> Vec<CourseDefinition> {
    parse_courses_from_header(source_url, course_json)
}

/// Strips a leading UTF-8 BOM (U+FEFF) if present.
///
/// Some tables (e.g. genocide insane) serve their header/data JSON with a BOM,
/// which `serde_json` refuses to parse.
pub(crate) fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// Table URLs in a form that can be compared without parsing again.
/// Configured URLs are stored as typed while list imports store the parsed
/// form, and some hosts are listed as `http://` but configured as `https://`,
/// so http and https URLs compare by host, port, path and query without the
/// scheme. A URL that does not parse only equals itself.
#[derive(Debug, Default)]
pub(crate) struct TableUrlSet {
    keys: HashSet<String>,
    unparsed: HashSet<String>,
}

impl TableUrlSet {
    pub(crate) fn new<'a>(urls: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = Self::default();
        for url in urls {
            set.insert(url);
        }
        set
    }

    /// Adds `url` and returns whether it was not in the set yet.
    pub(crate) fn insert(&mut self, url: &str) -> bool {
        match table_url_key(url) {
            Some(key) => self.keys.insert(key),
            None => self.unparsed.insert(url.to_owned()),
        }
    }

    /// Whether `url` names one of the tables in the set.
    pub(crate) fn contains(&self, url: &str) -> bool {
        match table_url_key(url) {
            Some(key) => self.keys.contains(&key),
            None => self.unparsed.contains(url),
        }
    }

    /// The number of distinct tables in the set.
    pub(crate) fn len(&self) -> usize {
        self.keys.len() + self.unparsed.len()
    }
}

/// The comparison form of a parsed table URL: without its fragment and, for
/// http and https, without its scheme. `None` when `url` does not parse.
pub(crate) fn table_url_key(url: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(url).ok()?;
    url.set_fragment(None);
    let serialized = url.as_str();
    match url.scheme() {
        "http" | "https" => Some(serialized[url.scheme().len() + "://".len()..].to_owned()),
        _ => Some(serialized.to_owned()),
    }
}

fn find_bmstable_meta(html: &str) -> Option<String> {
    html.split('<').skip(1).find_map(|fragment| {
        let (tag, _) = fragment.split_once('>')?;
        let (tag_name, attrs) = tag.split_once(|ch: char| ch.is_ascii_whitespace())?;
        if !tag_name.eq_ignore_ascii_case("meta") {
            return None;
        }
        let name = extract_attr(attrs, "name")?;
        if !name.eq_ignore_ascii_case("bmstable") {
            return None;
        }
        extract_attr(attrs, "content")
    })
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let search = format!("{attr}=\"");
    let lower = tag.to_ascii_lowercase();
    let start = lower.find(&search)? + search.len();
    let rest = &tag[start..];
    Some(rest[..rest.find('"')?].to_string())
}

fn resolve_url(base: &str, path: &str) -> String {
    let Ok(base) = reqwest::Url::parse(base) else {
        return path.to_string();
    };
    base.join(path).map(|url| url.to_string()).unwrap_or_else(|_| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_url_set_compares_the_parsed_forms() {
        let set =
            TableUrlSet::new(["https://example.com", "HTTPS://Example.com:443/a", "not a url"]);

        assert!(set.contains("https://example.com/"));
        assert!(set.contains("https://example.com/a"));
        assert!(!set.contains("http://example.com/a/"));
        assert!(!set.contains("https://example.com/b"));
        assert!(set.contains("not a url"));
        assert!(!set.contains("also not a url"));
    }

    #[test]
    fn table_url_set_treats_http_and_https_as_the_same_table() {
        // The default sources list rattoto10 as https, the darksabun list as http.
        let set = TableUrlSet::new([
            "https://rattoto10.jounin.jp/table.html",
            "https://example.com:8443/a",
        ]);

        assert!(set.contains("http://rattoto10.jounin.jp/table.html"));
        // A fragment is not part of the location.
        assert!(set.contains("http://rattoto10.jounin.jp/table.html#top"));
        // Ports and paths still tell tables apart.
        assert!(!set.contains("http://example.com/a"));
        assert!(!set.contains("http://rattoto10.jounin.jp/table_insane.html"));
    }

    #[test]
    fn table_url_set_insert_reports_a_new_location_once() {
        let mut set = TableUrlSet::default();

        assert!(set.insert("https://example.com"));
        assert!(!set.insert("https://example.com/"));
        assert!(set.insert("not a url"));
        assert!(!set.insert("not a url"));
        assert!(set.contains("https://example.com"));
    }

    #[test]
    fn only_the_retired_ln_header_is_redirected() {
        let old = "https://mocha-repository.info/table/ln_header.json";
        assert_eq!(json_header_url(old), LN_HEADER_URL);
        assert_eq!(json_header_url(LN_HEADER_URL), LN_HEADER_URL);
        let custom = "https://example.org/table/ln_header.json";
        assert_eq!(json_header_url(custom), custom);
        let tables = crate::config::app_config::AppConfig::default().tables;
        assert!(tables.sources.iter().any(|source| source.url == LN_HEADER_URL));
        assert!(!tables.sources.iter().any(|source| source.url == old));
    }

    #[test]
    fn json_headers_are_recognized_by_their_path() {
        for url in [
            "https://example.com/table/header.json",
            "https://example.com/table/header.json#top",
            "https://example.com/table/header.json?v=1",
            "https://example.com/table/HEADER.JSON#top",
            "not a url.json",
        ] {
            assert!(is_json_header_url(url), "{url}");
        }
        for url in [
            "https://example.com/table/",
            "https://example.com/table.html?next=header.json",
            "https://example.com/table.json/",
            "https://example.com/table/header.jsonl",
            "not a url",
        ] {
            assert!(!is_json_header_url(url), "{url}");
        }
    }

    /// Serves the LN header and data files under `/table/` for `requests`
    /// connections, whatever query string the request carries.
    async fn serve_ln_table_files(requests: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let read = stream.read(&mut request).await.unwrap();
                let path = String::from_utf8_lossy(&request[..read])
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let body = match path.trim_start_matches('/') {
                    path if path.starts_with("table/ln_header.json") => {
                        include_str!("../../../bmz-ir-web/public/table/ln_header.json")
                    }
                    path if path.starts_with("table/ln_data.json") => {
                        include_str!("../../../bmz-ir-web/public/table/ln_data.json")
                    }
                    _ => "",
                };
                let response = if body.is_empty() {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn a_json_header_is_fetched_as_json_with_a_fragment_or_query() {
        // One header and one data request per source URL.
        let server = serve_ln_table_files(6).await;
        let client = build_difficulty_table_client().unwrap();
        for suffix in ["", "#top", "?v=1"] {
            let url = format!("{server}/table/ln_header.json{suffix}");
            let table = fetch_difficulty_table_with_client(&client, &url, 0)
                .await
                .unwrap_or_else(|error| panic!("{url}: {error:#}"));
            assert_eq!(table.source_url, url);
            assert_eq!(table.head_url, url);
            assert!(!table.entries.is_empty(), "{url}");
        }
    }

    #[tokio::test]
    async fn relative_data_urls_resolve_against_the_header_directory() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let requests = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let recorded = Arc::clone(&requests);
        tokio::spawn(async move {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let read = stream.read(&mut request).await.unwrap();
                let path = String::from_utf8_lossy(&request[..read])
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                recorded.lock().unwrap().push(path.clone());
                let route = path.split('?').next().unwrap_or_default();
                let body = match route {
                    "/dir/header.json" => r#"{"name":"Test","symbol":"t","data_url":"data.json"}"#,
                    "/dir/data.json" => {
                        r#"[{"md5":"0123456789abcdef0123456789abcdef","level":1,"title":"T","artist":"A"}]"#
                    }
                    _ => "",
                };
                let response = if body.is_empty() {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        });

        let client = build_difficulty_table_client().unwrap();
        for suffix in ["#/intro", "?ref=a/b"] {
            let url = format!("http://{address}/dir/header.json{suffix}");
            let table = fetch_difficulty_table_with_client(&client, &url, 0)
                .await
                .unwrap_or_else(|error| panic!("{url}: {error:#}"));
            assert_eq!(table.source_url, url);
            assert_eq!(table.entries.len(), 1);
        }
        assert_eq!(
            *requests.lock().unwrap(),
            ["/dir/header.json", "/dir/data.json", "/dir/header.json?ref=a/b", "/dir/data.json",]
        );
    }

    #[tokio::test]
    async fn query_url_json_headers_and_html_pages_are_both_fetched() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let requests = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let recorded = Arc::clone(&requests);
        tokio::spawn(async move {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let read = stream.read(&mut request).await.unwrap();
                let path = String::from_utf8_lossy(&request[..read])
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                recorded.lock().unwrap().push(path.clone());
                let (content_type, body) = match path.as_str() {
                    "/dir/get?file=header.json" | "/dir/header.json" => (
                        "application/json",
                        r#"{"name":"Test","symbol":"T","data_url":"data.json"}"#,
                    ),
                    "/dir/table.html?next=header.json" => (
                        "text/html",
                        r#"<html><head><meta name="bmstable" content="header.json"></head></html>"#,
                    ),
                    "/dir/data.json" => (
                        "application/json",
                        r#"[{"md5":"0123456789abcdef0123456789abcdef","level":1,"title":"T","artist":"A"}]"#,
                    ),
                    _ => ("text/plain", ""),
                };
                let response = if body.is_empty() {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        });

        let client = build_difficulty_table_client().unwrap();
        let query_header = format!("http://{address}/dir/get?file=header.json");
        let table = fetch_difficulty_table_with_client(&client, &query_header, 0)
            .await
            .unwrap_or_else(|error| panic!("{query_header}: {error:#}"));
        assert_eq!(table.source_url, query_header);
        assert_eq!(table.head_url, query_header);
        assert_eq!(table.entries.len(), 1);

        let html_page = format!("http://{address}/dir/table.html?next=header.json");
        let table = fetch_difficulty_table_with_client(&client, &html_page, 0)
            .await
            .unwrap_or_else(|error| panic!("{html_page}: {error:#}"));
        assert_eq!(table.source_url, html_page);
        assert_eq!(table.head_url, format!("http://{address}/dir/header.json"));
        assert_eq!(table.entries.len(), 1);

        assert_eq!(
            *requests.lock().unwrap(),
            [
                "/dir/get?file=header.json",
                "/dir/data.json",
                "/dir/table.html?next=header.json",
                "/dir/header.json",
                "/dir/data.json",
            ]
        );
    }

    #[test]
    fn ln_archive_keeps_mocha_course_keys_names_charts_and_constraints() {
        use bmz_core::course::{CourseConstraints, CourseKind};
        use sha2::{Digest, Sha256};

        let old = "https://mocha-repository.info/table/ln_header.json";
        let header: HeaderJson =
            serde_json::from_str(include_str!("../../../bmz-ir-web/public/table/ln_header.json"))
                .unwrap();
        let entries: Vec<DataEntry> =
            serde_json::from_str(include_str!("../../../bmz-ir-web/public/table/ln_data.json"))
                .unwrap();
        assert_eq!(header.data_url.into_vec(), ["ln_data.json"]);
        assert_eq!(entries.len(), 485);
        let expected = CourseConstraints::from_beatoraja_names(["grade_mirror", "gauge_lr2", "ln"]);
        for source in [old, LN_HEADER_URL] {
            let courses = parse_courses_from_header(source, &header.course);
            assert_eq!(courses.len(), 13);
            // Pin the title and ordered MD5s of each Mocha course, independently of its URL.
            let mut identity = Sha256::new();
            for (index, course) in courses.iter().enumerate() {
                assert_eq!(course.key, format!("table:{source}#{index}"));
                assert_eq!(course.kind, CourseKind::Dan);
                assert_eq!(course.constraints, expected);
                assert_eq!(course.entries.len(), 4);
                assert_eq!(course.trophies.len(), 3);
                identity.update(course.title.as_bytes());
                identity.update(b":");
                for chart in &course.entries {
                    let md5 = chart.md5.as_deref().unwrap();
                    assert!(entries.iter().any(|e| e.md5.as_deref() == Some(md5)));
                    identity.update(md5.as_bytes());
                }
                identity.update(b"\n");
            }
            assert_eq!(
                format!("{:x}", identity.finalize()),
                "678d1508e827d93e024ad70d7f2642c3cdbca2c3378f4b0e731d4076930a0e0e"
            );
        }
    }

    #[test]
    fn invalid_json_reports_response_details_and_bounded_unicode_preview() {
        let response = TableResponse {
            stage: "data",
            requested_url: "https://example.com/data".into(),
            final_url: "https://example.com/redirected".into(),
            status: reqwest::StatusCode::OK,
            content_type: "text/html".into(),
            body: format!("<html>\n{}SECRET_TAIL", "あ".repeat(300)),
        };
        let error = format!("{:#}", response.parse_json::<Vec<DataEntry>>().err().unwrap());
        for detail in [
            "stage=data",
            "url=https://example.com/data",
            "final_url=https://example.com/redirected",
            "status=200 OK",
            "content_type=\"text/html\"",
            "expected value at line 1 column 1",
            "…",
        ] {
            assert!(error.contains(detail), "missing {detail}: {error}");
        }
        assert!(!error.contains("SECRET_TAIL"));
        assert!(!error.contains('\n'));
    }

    #[test]
    fn find_bmstable_meta_extracts_content() {
        let html = r#"<html><head><meta name="bmstable" content="header.json"></head></html>"#;
        assert_eq!(find_bmstable_meta(html), Some("header.json".to_string()));
    }

    #[test]
    fn find_bmstable_meta_handles_content_before_name() {
        let html = r#"<meta content="header.json" name="bmstable">"#;
        assert_eq!(find_bmstable_meta(html), Some("header.json".to_string()));
    }

    #[test]
    fn find_bmstable_meta_ignores_other_meta_tags_on_same_line() {
        let html = r#"<!doctype html><html><head><meta charset="utf-8"/><meta name="viewport" content="width=device-width, initial-scale=1"/><meta name="bmstable" content="header.json"/></head></html>"#;
        assert_eq!(find_bmstable_meta(html), Some("header.json".to_string()));
    }

    #[test]
    fn find_bmstable_meta_returns_none_when_absent() {
        assert_eq!(find_bmstable_meta("<html></html>"), None);
    }

    #[test]
    fn strip_bom_removes_leading_bom() {
        assert_eq!(strip_bom("\u{feff}{\"a\":1}"), "{\"a\":1}");
        assert_eq!(strip_bom("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn parse_header_json_with_bom() {
        let body = "\u{feff}{\"name\":\"X\",\"symbol\":\"x\",\"data_url\":\"score.json\"}";
        let header: HeaderJson =
            serde_json::from_str(strip_bom(body)).expect("BOM-prefixed header should parse");
        assert_eq!(header.name, "X");
    }

    #[test]
    fn parse_header_with_mixed_level_order() {
        let body = r#"{"name":"X","symbol":"x","data_url":"score.json",
            "level_order":[1,2,3,"???"]}"#;
        let header: HeaderJson =
            serde_json::from_str(body).expect("mixed numeric/string level_order should parse");
        assert_eq!(header.level_order, vec!["1", "2", "3", "???"]);
    }

    #[test]
    fn table_mode_uses_exact_beatoraja_hints() {
        for (hint, expected) in [
            ("beat-5k", "5K"),
            ("beat-7k", "7K"),
            ("beat-10k", "10K"),
            ("beat-14k", "14K"),
            ("popn-5k", "9K"),
            ("popn-9k", "9K"),
            ("keyboard-24k", "24K"),
            ("keyboard-24k-double", "48K"),
        ] {
            let header: HeaderJson = serde_json::from_value(serde_json::json!({
                "name": "Table", "symbol": "T", "mode": hint
            }))
            .unwrap();
            assert_eq!(header.mode.as_deref(), Some(expected));
        }
        for invalid in [
            serde_json::json!(""),
            serde_json::json!(" beat-7k"),
            serde_json::json!("BEAT-7K"),
            serde_json::json!("7K"),
            serde_json::json!(0),
            serde_json::json!(null),
            serde_json::json!({"mode": "beat-7k"}),
        ] {
            let header: HeaderJson = serde_json::from_value(serde_json::json!({
                "name": "Table", "symbol": "T", "mode": invalid
            }))
            .unwrap();
            let entry: DataEntry =
                serde_json::from_value(serde_json::json!({"mode": invalid})).unwrap();
            assert_eq!(entry.mode.or(header.mode), None, "{invalid}");
        }
    }

    #[test]
    fn table_level_symbol_prefers_tag_and_falls_back_to_symbol() {
        let tagged: HeaderJson =
            serde_json::from_str(r#"{"name":"X","symbol":"★","tag":"st","data_url":"score.json"}"#)
                .unwrap();
        let untagged: HeaderJson =
            serde_json::from_str(r#"{"name":"X","symbol":"★","data_url":"score.json"}"#).unwrap();

        assert_eq!(table_level_symbol(&tagged), "st");
        assert_eq!(table_level_symbol(&untagged), "★");
    }

    #[test]
    fn data_rule_remaps_and_excludes_levels() {
        let rule =
            HashMap::from([("1".to_string(), "10".to_string()), ("2".to_string(), String::new())]);

        assert_eq!(map_merged_level("1".to_string(), Some(&rule)), Some("10".to_string()));
        assert_eq!(map_merged_level("2".to_string(), Some(&rule)), None);
        assert_eq!(map_merged_level("3".to_string(), Some(&rule)), Some("3".to_string()));
    }

    #[test]
    fn parent_hashes_accept_single_values_arrays_and_legacy_rows() {
        let hash = "a1".repeat(16);
        for value in
            [serde_json::json!(hash), serde_json::json!([hash.to_uppercase(), hash, 7, "bad"])]
        {
            let entry: DataEntry =
                serde_json::from_value(serde_json::json!({"org_md5":value})).unwrap();
            assert_eq!(entry.org_md5, std::slice::from_ref(&hash));
        }
        let entry: DataEntry = serde_json::from_str("{}").unwrap();
        assert!(entry.org_md5.is_empty());
    }

    #[test]
    fn parse_download_metadata_aliases() {
        let entry: DataEntry = serde_json::from_str(
            r#"{
                "level": "1",
                "md5": "00112233445566778899aabbccddeeff",
                "url": " https://example.com/song ",
                "url_diff": "https://example.com/diff",
                "ipfs": "/ipfs/bafy-main",
                "ipfs_diff": "/ipfs/bafy-diff"
            }"#,
        )
        .unwrap();

        assert_eq!(trimmed_or_default(entry.url), "https://example.com/song");
        assert_eq!(entry.appendurl.as_deref(), Some("https://example.com/diff"));
        assert_eq!(entry.ipfs.as_deref(), Some("/ipfs/bafy-main"));
        assert_eq!(entry.appendipfs.as_deref(), Some("/ipfs/bafy-diff"));
    }

    #[test]
    fn parse_download_metadata_accepts_all_append_aliases() {
        let cases = [
            r#"{"appendurl":"https://example.com/diff","appendipfs":"/ipfs/diff"}"#,
            r#"{"appendUrl":"https://example.com/diff","appendIpfs":"/ipfs/diff"}"#,
            r#"{"appendURL":"https://example.com/diff","append_ipfs":"/ipfs/diff"}"#,
            r#"{"append_url":"https://example.com/diff","ipfsDiff":"/ipfs/diff"}"#,
            r#"{"urlDiff":"https://example.com/diff","ipfs_diff":"/ipfs/diff"}"#,
            r#"{"url_diff":"https://example.com/diff","appendIpfs":"/ipfs/diff"}"#,
        ];

        for body in cases {
            let entry: DataEntry = serde_json::from_str(body).unwrap();
            assert_eq!(entry.appendurl.as_deref(), Some("https://example.com/diff"));
            assert_eq!(entry.appendipfs.as_deref(), Some("/ipfs/diff"));
        }
    }

    #[test]
    fn resolve_url_handles_relative_path() {
        assert_eq!(
            resolve_url("https://example.com/table/", "header.json"),
            "https://example.com/table/header.json"
        );
    }

    #[test]
    fn resolve_url_passes_through_absolute_url() {
        assert_eq!(
            resolve_url("https://base.com/", "https://other.com/header.json"),
            "https://other.com/header.json"
        );
    }

    #[test]
    fn resolve_url_strips_dot_slash_prefix() {
        assert_eq!(
            resolve_url("https://example.com/table/index.html", "./header.json"),
            "https://example.com/table/header.json"
        );
    }

    #[test]
    fn resolve_url_ignores_slashes_in_the_base_query_and_fragment() {
        for base in [
            "https://example.com/dir/header.json#/intro",
            "https://example.com/dir/header.json?ref=a/b",
        ] {
            assert_eq!(
                resolve_url(base, "data.json"),
                "https://example.com/dir/data.json",
                "{base}"
            );
        }
    }

    // Integration test: parse the full Stella header JSON exactly as it arrives
    // from HTTP (via HeaderJson deserialization) and verify courses are extracted.
    #[test]
    fn parse_stella_header_json_extracts_courses() {
        let header_json = r#"{
  "name": "Stella",
  "symbol": "st",
  "data_url": "score.json",
  "course": [[
    {
      "name": "Stella Skill Simulator 4th st0",
      "constraint": ["grade_mirror", "gauge_lr2", "ln"],
      "trophy": [
        {"name": "silvermedal", "missrate": 5.0, "scorerate": 70.0},
        {"name": "goldmedal",   "missrate": 2.5, "scorerate": 85.0}
      ],
      "md5": [
        "349bc491ec40d5595412637d8a4c8d2e",
        "baee0a1921fc5041b44d7d87c7b5548d",
        "72b1ce4b2051bd2a396dfa11a2d785ee",
        "3a1661a3eaafa13f976e1010d5b87ca0"
      ]
    },
    {
      "name": "Stella Skill Simulator 4th st1",
      "constraint": ["grade_mirror", "gauge_lr2", "ln"],
      "trophy": [
        {"name": "silvermedal", "missrate": 5.0, "scorerate": 70.0},
        {"name": "goldmedal",   "missrate": 2.5, "scorerate": 85.0}
      ],
      "md5": [
        "a87c666d3232097ac5359d6913ad5b23",
        "d26ad712ceef97a5a843226bd77553eb",
        "965d42e6aa003f95958cd7bcf3a59bec",
        "8b327890a493ead1825472d4c4f7bc79"
      ]
    }
  ]]
}"#;

        // Simulate how fetch_difficulty_table deserializes the header
        let header: HeaderJson = serde_json::from_str(header_json).expect("header parse failed");
        assert_eq!(header.name, "Stella");
        assert!(header.course.is_some(), "course field should be present");

        let courses =
            parse_courses_from_header("https://stellabms.xyz/st/table.html", &header.course);
        assert_eq!(courses.len(), 2, "should have parsed 2 courses");
        assert_eq!(courses[0].title, "Stella Skill Simulator 4th st0");
        assert_eq!(courses[0].entries.len(), 4);
        assert_eq!(courses[0].entries[0].md5.as_deref(), Some("349bc491ec40d5595412637d8a4c8d2e"));
    }

    #[test]
    fn parse_dpdelta_charts_course_extracts_sha256_entries() {
        let value = serde_json::json!([[
            {
                "name": "GENOSIDE 2018 DP段位認定 初段",
                "constraint": ["grade_random", "gauge_lr2"],
                "trophy": [],
                "charts": [
                    {
                        "title": "f.alive",
                        "artist": "Is-m",
                        "sha256": "e6c65d09e9e2caf078efd7a1471886a1c916350dde05606a82e00448e988a09d"
                    }
                ]
            }
        ]]);

        let courses = parse_courses_from_header(
            "https://deltabms.yaruki0.net/table/data/dpdelta_head.json",
            &Some(value),
        );

        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0].entries[0].title_hint, "f.alive");
        assert_eq!(
            courses[0].entries[0].sha256.as_deref(),
            Some("e6c65d09e9e2caf078efd7a1471886a1c916350dde05606a82e00448e988a09d")
        );
    }

    #[test]
    fn mixed_md5_and_charts_courses_skip_only_invalid_course() {
        let value = serde_json::json!([[
            {
                "name": "MD5 course",
                "constraint": ["grade_mirror"],
                "md5": ["349bc491ec40d5595412637d8a4c8d2e"]
            },
            {
                "name": "Invalid course"
            },
            {
                "name": "Charts course",
                "constraint": ["grade_mirror"],
                "charts": [
                    {
                        "title": "Spectacles Bridge",
                        "md5": "97e192275ca1f8295caf2d7db8145049"
                    }
                ]
            }
        ]]);

        let courses =
            parse_courses_from_header("https://rattoto10.jounin.jp/table.html", &Some(value));

        assert_eq!(courses.len(), 2);
        assert_eq!(courses[0].title, "MD5 course");
        assert!(courses[0].key.ends_with("#0"));
        assert_eq!(courses[1].title, "Charts course");
        assert!(courses[1].key.ends_with("#2"));
        assert_eq!(courses[1].entries[0].title_hint, "Spectacles Bridge");
    }

    #[test]
    fn legacy_grade_header_uses_beatoraja_constraints() {
        let value = serde_json::json!([
            {
                "name": "Legacy Grade",
                "md5": ["349bc491ec40d5595412637d8a4c8d2e"]
            }
        ]);

        let courses =
            parse_legacy_grades_from_header("https://example.com/legacy/table.html", &Some(value));

        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0].kind, bmz_core::course::CourseKind::Dan);
        assert_eq!(
            courses[0].constraints.class,
            bmz_core::course::CourseClassConstraint::GradeMirrorAllowed
        );
        assert_eq!(courses[0].constraints.gauge, bmz_core::course::CourseGaugeConstraint::Lr2);
    }
}
