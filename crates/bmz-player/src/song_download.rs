use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use reqwest::{Response, Url};
use serde_json::Value;
use sha2::Digest;
use std::io::Write;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

mod bulk;
mod differential;
pub use differential::MergeDownload;
pub(crate) use differential::plan_package;
mod http_response;
mod manager;
mod network;
mod registration;
mod transfer_key;
pub use bulk::{
    BulkDownloadBatch, BulkDownloadCounts, BulkDownloadPlan, BulkDownloadPreview,
    BulkDownloadScope, prepare_bulk_download,
};
pub(crate) use registration::verify_scan_downloads;
pub use registration::{
    DownloadScanRegistration, attach_download_registrations, downloaded_chart_identities,
    verify_download_registrations,
};
#[cfg(test)]
mod archive_tests;
#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
pub(crate) mod test_support;
pub use manager::{
    ChartDownloadManager, DownloadControl, DownloadServices, DownloadState, DownloadTask,
    DownloadTaskId,
};

use crate::config::app_config::ChartDownloadsConfig;

const MAX_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChartDownloadMetadata {
    pub mode: Option<String>,
    pub md5: String,
    pub sha256: String,
    pub url: String,
    pub append_url: String,
    pub ipfs: String,
    pub append_ipfs: String,
    pub org_md5: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartDownloadSource {
    Ipfs,
    Http,
}

impl ChartDownloadSource {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ipfs => "IPFS",
            Self::Http => "HTTP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingChartAction {
    Ipfs { api_url: String, cids: Vec<String> },
    Http { api_url: String, md5: String, sha256: String },
    HttpDifference { url: String },
    Browser(Vec<String>),
    Unavailable,
}

/// 取得方法に応じた保存先フォルダを返す。指定したフォルダの直下に取得物を置く。
pub fn save_dir_for_action(
    config: &ChartDownloadsConfig,
    action: &MissingChartAction,
    data_dir: &Path,
) -> PathBuf {
    match action {
        MissingChartAction::Ipfs { .. } => config.ipfs_save_path(data_dir),
        _ => config.http_save_path(data_dir),
    }
}

#[derive(Debug, Clone)]
pub struct ChartDownloadRequest {
    pub keep_archive: bool,
    pub merge: MergeDownload,
    pub request_id: u64,
    pub identity: ChartDownloadIdentity,
    pub action: MissingChartAction,
    pub title: String,
    pub save_dir: PathBuf,
}

impl ChartDownloadRequest {
    fn only_difference(&self) -> bool {
        match &self.action {
            MissingChartAction::HttpDifference { .. } => true,
            MissingChartAction::Ipfs { cids, .. } => {
                cids.as_slice() == std::slice::from_ref(&self.merge.append_ipfs)
            }
            _ => false,
        }
    }
    fn keeps_archive(&self) -> bool {
        self.keep_archive && matches!(self.action, MissingChartAction::Http { .. })
    }
}

#[derive(Debug, Clone)]
pub struct ChartDownloadResult {
    pub residual_path: Option<PathBuf>,
    pub(crate) archive_cache_key: Option<[u8; 32]>,
    /// SHA-256 of the downloaded archive bytes, in download order for IPFS.
    pub archive_sha256: Option<[u8; 32]>,
    pub request_id: u64,
    pub identity: ChartDownloadIdentity,
    pub source: ChartDownloadSource,
    pub root_dir: PathBuf,
    /// Committed directory or archive file to scan, never the private staging path.
    pub scan_path: PathBuf,
}

impl ChartDownloadResult {
    fn is_present(&self) -> bool {
        if crate::song_archive::is_archive(&self.scan_path) {
            self.scan_path.is_file()
        } else {
            self.scan_path.is_dir()
        }
    }
}

/// File hashes, independent of the table row and the local chart registration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ChartDownloadIdentity {
    pub sha256: Option<[u8; 32]>,
    pub md5: Option<[u8; 16]>,
}

impl ChartDownloadIdentity {
    pub fn overlaps(&self, other: &Self) -> bool {
        match (self.sha256, other.sha256) {
            (Some(a), Some(b)) => {
                a == b
                    && match (self.md5, other.md5) {
                        (Some(a), Some(b)) => a == b,
                        _ => true,
                    }
            }
            _ => self.md5.is_some() && self.md5 == other.md5,
        }
    }
    pub fn from_metadata(metadata: &ChartDownloadMetadata) -> Self {
        Self {
            sha256: crate::storage::common::hex_to_hash(metadata.sha256.trim()).ok(),
            md5: crate::storage::common::hex_to_hash(metadata.md5.trim()).ok(),
        }
    }

    pub fn matches(&self, chart: &crate::storage::library_db::ChartListItem) -> bool {
        if let Some(sha256) = self.sha256 {
            chart.sha256 == sha256 && self.md5.is_none_or(|md5| chart.md5 == md5)
        } else {
            self.md5.is_some_and(|md5| chart.md5 == md5)
        }
    }
}

pub fn registered_download_identity(
    db: &crate::storage::library_db::LibraryDatabase,
    identity: &ChartDownloadIdentity,
    scan_path: &Path,
) -> Result<bool> {
    Ok(downloaded_chart_identities(db, scan_path)?
        .iter()
        .any(|registered| identity.overlaps(registered)))
}

/// A retry fetched the same archive bytes as the attempt that lacked the
/// requested chart, so saving it again would only add a duplicate artifact.
#[derive(Debug)]
pub struct ArchiveUnchanged;

impl std::fmt::Display for ArchiveUnchanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the source returned the same archive as the previous attempt")
    }
}

impl std::error::Error for ArchiveUnchanged {}

#[derive(Debug)]
pub struct ChartDownloadFailure {
    pub title: String,
    pub error: anyhow::Error,
}

#[derive(Debug, Default)]
pub struct ChartDownloadBatchResult {
    pub completed: Vec<ChartDownloadResult>,
    pub failures: Vec<ChartDownloadFailure>,
}

pub fn choose_missing_chart_action(
    config: &ChartDownloadsConfig,
    metadata: &ChartDownloadMetadata,
) -> MissingChartAction {
    let cids = [&metadata.ipfs, &metadata.append_ipfs]
        .into_iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if config.ipfs_enabled && !config.ipfs_api_url.trim().is_empty() && !cids.is_empty() {
        return MissingChartAction::Ipfs { api_url: config.ipfs_api_url.trim().to_string(), cids };
    }

    let identity = ChartDownloadIdentity::from_metadata(metadata);
    let http_api_url = config.effective_http_api_url();
    if config.http_enabled
        && crate::config::download_sources::template_supports_hashes(
            http_api_url,
            identity.md5.is_some(),
            identity.sha256.is_some(),
        )
    {
        return MissingChartAction::Http {
            api_url: http_api_url.to_string(),
            md5: identity
                .md5
                .map(|hash| crate::storage::common::hash_to_hex(&hash))
                .unwrap_or_default(),
            sha256: identity
                .sha256
                .map(|hash| crate::storage::common::hash_to_hex(&hash))
                .unwrap_or_default(),
        };
    }

    if config.merge_existing
        && config.http_enabled
        && !config.http_keep_archive
        && (identity.md5.is_some() || identity.sha256.is_some())
        && !metadata.org_md5.is_empty()
        && let Ok(url) = Url::parse(metadata.append_url.trim())
        && validate_http_scheme(&url).is_ok()
        && (crate::song_merge::is_chart(Path::new(url.path()))
            || bmz_song_resource::archive_extension(url.path()).is_some())
    {
        return MissingChartAction::HttpDifference { url: url.into() };
    }
    let urls = validated_browser_urls([&metadata.url, &metadata.append_url]);
    if urls.is_empty() {
        MissingChartAction::Unavailable
    } else {
        MissingChartAction::Browser(urls)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_browser_url(url: &str) -> Result<()> {
    // xdg-open via desktop_command keeps the tar launcher's PipeWire paths out of the browser.
    crate::external_process::desktop_command("xdg-open").arg(url).spawn()?;
    Ok(())
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn open_browser_url(url: &str) -> Result<()> {
    Ok(webbrowser::open(url)?)
}

pub fn open_browser_urls(urls: &[String]) -> Result<usize> {
    let urls = validated_browser_urls(urls.iter());
    for url in &urls {
        open_browser_url(url).with_context(|| format!("ブラウザでURLを開けませんでした: {url}"))?;
    }
    Ok(urls.len())
}

pub fn validated_browser_urls<'a>(urls: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut seen = HashSet::new();
    urls.into_iter()
        .filter_map(|value| {
            let value = value.trim();
            let parsed = Url::parse(value).ok()?;
            if !matches!(parsed.scheme(), "http" | "https") || !seen.insert(value.to_string()) {
                return None;
            }
            Some(value.to_string())
        })
        .collect()
}

#[cfg(test)]
mod public_url_tests {
    use super::*;

    #[test]
    fn browser_urls_reject_non_http_and_deduplicate() {
        let https = "https://example.test/song".to_string();
        let duplicate = https.clone();
        let file = "file:///tmp/song".to_string();
        assert_eq!(validated_browser_urls([&https, &duplicate, &file]), vec![https]);
    }
}

pub async fn download_chart(request: ChartDownloadRequest) -> Result<ChartDownloadResult> {
    download_chart_controlled(request, Arc::default(), Arc::default(), None).await
}

/// `previous_archive` is the archive digest of an attempt whose folder lacked
/// the requested chart. The same bytes fail with [`ArchiveUnchanged`].
async fn download_chart_controlled(
    request: ChartDownloadRequest,
    control: Arc<DownloadControl>,
    services: Arc<DownloadServices>,
    previous_archive: Option<[u8; 32]>,
) -> Result<ChartDownloadResult> {
    control.check()?;
    tokio::select! {
        biased;
        _ = control.cancelled() => bail!("download cancelled"),
        result = download_chart_inner(request, &control, &services, previous_archive) => result,
    }
}

async fn download_chart_inner(
    request: ChartDownloadRequest,
    control: &DownloadControl,
    services: &DownloadServices,
    previous_archive: Option<[u8; 32]>,
) -> Result<ChartDownloadResult> {
    control.set_state(DownloadState::Resolving);
    let source = match &request.action {
        MissingChartAction::Ipfs { .. } => ChartDownloadSource::Ipfs,
        MissingChartAction::Http { .. } | MissingChartAction::HttpDifference { .. } => {
            ChartDownloadSource::Http
        }
        MissingChartAction::Browser(_) | MissingChartAction::Unavailable => {
            bail!("ダウンロード以外の取得方法が指定されました")
        }
    };
    let root_dir = request.save_dir.clone();
    std::fs::create_dir_all(&root_dir)
        .with_context(|| format!("保存先を作成できませんでした: {}", root_dir.display()))?;

    let stamp = unique_stamp();
    let work_dir = root_dir.join(format!(".bmz-{stamp}.work"));
    std::fs::create_dir(&work_dir)
        .context("failed to exclusively create download work directory")?;
    let _cleanup = DownloadCleanup::new(work_dir.clone());
    let archive_path = work_dir.join("archive.download");
    let staging_dir = work_dir.join("extracted");
    std::fs::create_dir(&staging_dir).with_context(|| {
        format!("展開用フォルダを作成できませんでした: {}", staging_dir.display())
    })?;

    let initial_url = match &request.action {
        MissingChartAction::HttpDifference { url } => Url::parse(url)?,
        MissingChartAction::Http { api_url, md5, sha256 } => {
            expand_http_api_url(api_url, md5, sha256)?
        }
        MissingChartAction::Ipfs { api_url, cids } => ipfs_download_url(
            api_url,
            cids.first().context("IPFS action requires at least one CID")?,
        )?,
        _ => unreachable!("download action was checked above"),
    };
    let network = if matches!(request.action, MissingChartAction::HttpDifference { .. }) {
        network::DownloadResolver::public(&initial_url, services).await?
    } else {
        network::DownloadResolver::new(&initial_url, services.resolver(), services.timeout())
            .await?
    };
    let client = download_client(&network, services)?;
    if request.merge.enabled(&request)
        && let Some(result) =
            differential::try_difference(&request, &network, &client, services, control, &work_dir)
                .await?
    {
        return Ok(result);
    }

    anyhow::ensure!(
        !matches!(request.action, MissingChartAction::HttpDifference { .. }),
        "difference not installed: verify the base folder, resources and distribution page"
    );
    let mut cache_owner = None;
    let mut archive_hasher = sha2::Sha256::new();
    let ensure_changed = |hasher: &sha2::Sha256| -> Result<()> {
        if previous_archive
            .is_some_and(|previous| previous == <[u8; 32]>::from(hasher.clone().finalize()))
        {
            return Err(ArchiveUnchanged.into());
        }
        Ok(())
    };
    let hash_hint = match &request.action {
        MissingChartAction::Ipfs { api_url, cids } => {
            anyhow::ensure!(!cids.is_empty(), "IPFS action requires at least one CID");
            for (index, cid) in cids.iter().enumerate() {
                let response = request_ipfs_archive(&client, &network, api_url, cid).await?;
                save_response_controlled(response, &archive_path, control, &mut archive_hasher)
                    .await?;
                let package_dir = staging_dir.join(format!(".package-{index}"));
                std::fs::create_dir(&package_dir)?;
                {
                    let _permit = services
                        .extraction
                        .acquire()
                        .await
                        .context("archive extraction queue closed")?;
                    control.check()?;
                    control.set_state(DownloadState::Extracting);
                    extract_archive_controlled(&archive_path, &package_dir, control)?;
                }
                merge_ipfs_package(&package_dir, &staging_dir)?;
                std::fs::remove_file(&archive_path).ok();
                if index + 1 < cids.len() {
                    tracing::debug!("extracting additional IPFS package");
                }
            }
            // Packages are extracted one by one, so compare once all are read.
            ensure_changed(&archive_hasher)?;
            normalize_ipfs_arg(cids.first().expect("IPFS action has at least one CID"))?
        }
        MissingChartAction::Http { api_url, md5, sha256 } => {
            let scope =
                format!("{}\n{}\n{}", request.save_dir.display(), api_url, request.keeps_archive());
            let api_url = expand_http_api_url(api_url, md5, sha256)?;
            let response = network
                .request(&client, reqwest::Method::GET, api_url)
                .await?
                .error_for_status()
                .map_err(reqwest::Error::without_url)?;
            let metadata_base = response.url().clone();
            let (mut archive_url, direct_response) = match http_response::inspect(response).await? {
                http_response::HttpPayload::Metadata(value) => {
                    let download_url = http_response::metadata_download_url(&value)?;
                    (resolve_http_url(&metadata_base, download_url)?, None)
                }
                http_response::HttpPayload::Archive(response, prefix) => {
                    (response.url().clone(), Some((response, prefix)))
                }
            };
            archive_url.set_fragment(None);
            network.check_url(&archive_url).await?;
            let key: [u8; 32] =
                sha2::Sha256::digest(format!("{scope}\n{archive_url}").as_bytes()).into();
            // The first owner publishes a saved directory or archive. Followers keep
            // their own hashes and verify each one after the shared partial scan.
            let mut direct_response = direct_response;
            while !request.merge.enabled(&request) {
                control.check()?;
                let (shared, owner) = {
                    let mut cache = services.archives.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(shared) = cache.get(&key) {
                        (Arc::clone(shared), false)
                    } else {
                        let shared = Arc::new(manager::SharedArchive::default());
                        cache.insert(key, Arc::clone(&shared));
                        (shared, true)
                    }
                };
                if owner {
                    cache_owner = Some(ArchiveOwner { services, key, shared, completed: false });
                    break;
                }
                // A cancelled owner releases its claim; a waiting task can take
                // over without inheriting the other task's cancellation.
                // Register for the wake-up before reading to avoid a lost notify.
                let ready = shared.ready.notified();
                tokio::pin!(ready);
                ready.as_mut().enable();
                let cached = shared.result.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match cached {
                    Some(Ok(mut result)) if result.is_present() => {
                        result.request_id = request.request_id;
                        result.identity = request.identity;
                        return Ok(result);
                    }
                    Some(_) => {
                        let mut cache = services.archives.lock().unwrap_or_else(|e| e.into_inner());
                        if cache.get(&key).is_some_and(|current| Arc::ptr_eq(current, &shared)) {
                            cache.remove(&key);
                        }
                    }
                    None => {
                        // Do not keep an unread archive stream open while the
                        // owner downloads; a takeover requests it again.
                        direct_response = None;
                        ready.await;
                    }
                }
            }
            let archive_response = match direct_response.take() {
                Some(response) => response,
                None => (
                    network
                        .request(&client, reqwest::Method::GET, archive_url)
                        .await?
                        .error_for_status()
                        .map_err(reqwest::Error::without_url)?,
                    Vec::new(),
                ),
            };
            anyhow::ensure!(
                !response_is_json(&archive_response.0),
                "archive endpoint returned JSON"
            );
            save_response_with_prefix(
                archive_response.0,
                archive_response.1,
                &archive_path,
                control,
                &mut archive_hasher,
            )
            .await?;
            // Compare before extracting so an unchanged retry costs no disk work.
            ensure_changed(&archive_hasher)?;
            {
                let _permit = services
                    .extraction
                    .acquire()
                    .await
                    .context("archive extraction queue closed")?;
                control.check()?;
                if request.keeps_archive() {
                    control.set_state(DownloadState::Validating);
                    crate::song_archive::inspect(&archive_path, &control.archive_control())?;
                } else {
                    control.set_state(DownloadState::Extracting);
                    extract_archive_controlled(&archive_path, &staging_dir, control)?;
                }
            }
            if md5.is_empty() { sha256.clone() } else { md5.clone() }
        }
        MissingChartAction::Browser(_)
        | MissingChartAction::HttpDifference { .. }
        | MissingChartAction::Unavailable => unreachable!(),
    };

    control.check()?;
    if request.merge.enabled(&request) {
        if let Some(result) = differential::install(&request, &staging_dir, control)? {
            return Ok(result);
        }
        differential::validate_separate(&request, &staging_dir)?;
    }
    let mut final_path = unique_final_dir(&root_dir, &request.title, &hash_hint);
    let staged = if request.keeps_archive() {
        let extension = crate::song_archive::detect_format(&archive_path)?.extension();
        let mut name = final_path.into_os_string();
        name.push(".");
        name.push(extension);
        final_path = PathBuf::from(name);
        &archive_path
    } else {
        &staging_dir
    };
    commit_staged(staged, &final_path, control, STAGED_RENAME_RETRY_LIMIT).await?;
    std::fs::remove_file(&archive_path).ok();

    let result = ChartDownloadResult {
        residual_path: None,
        archive_cache_key: cache_owner.as_ref().map(|owner| owner.key),
        archive_sha256: Some(archive_hasher.finalize().into()),
        request_id: request.request_id,
        identity: request.identity,
        source,
        root_dir,
        scan_path: final_path,
    };
    if let Some(owner) = &mut cache_owner {
        owner.shared.publish(Ok(result.clone()));
        owner.completed = true;
    }
    Ok(result)
}

struct ArchiveOwner<'a> {
    services: &'a DownloadServices,
    key: [u8; 32],
    shared: Arc<manager::SharedArchive>,
    completed: bool,
}

impl Drop for ArchiveOwner<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut cache = self.services.archives.lock().unwrap_or_else(|e| e.into_inner());
            if cache.get(&self.key).is_some_and(|current| Arc::ptr_eq(current, &self.shared)) {
                cache.remove(&self.key);
            }
            drop(cache);
            self.shared.publish(Err("archive owner ended".into()));
        }
    }
}

/// Downloads every request sequentially so one failed course stage does not
/// cancel acquisition of the remaining stages.
pub async fn download_charts(requests: Vec<ChartDownloadRequest>) -> ChartDownloadBatchResult {
    let mut result = ChartDownloadBatchResult::default();
    for request in requests {
        let title = request.title.clone();
        match download_chart(request).await {
            Ok(completed) => result.completed.push(completed),
            Err(error) => result.failures.push(ChartDownloadFailure { title, error }),
        }
    }
    result
}

fn download_client(
    network: &Arc<network::DownloadResolver>,
    services: &DownloadServices,
) -> Result<reqwest::Client> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("bmz-player/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(network::CONNECT_TIMEOUT)
        .timeout(services.timeout())
        .dns_resolver(Arc::clone(network))
        .redirect(reqwest::redirect::Policy::none());
    #[cfg(test)]
    let client = if services.use_system_proxy { client } else { client.no_proxy() };
    #[cfg(test)]
    let client = services
        .address_overrides
        .iter()
        .fold(client, |client, (host, addresses)| client.resolve_to_addrs(host, addresses));
    Ok(client.build()?)
}

async fn request_ipfs_archive(
    client: &reqwest::Client,
    network: &network::DownloadResolver,
    api_url: &str,
    cid: &str,
) -> Result<reqwest::Response> {
    let url = ipfs_download_url(api_url, cid)?;
    // Keep beatoraja-compatible GET endpoints and custom templates unchanged.
    // Only the generated RPC endpoint may retry a method rejection as POST.
    let response = network.request(client, reqwest::Method::GET, url.clone()).await?;
    let response = if response.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED
        && !api_url.contains("{cid}")
    {
        drop(response);
        network.request(client, reqwest::Method::POST, url).await?
    } else {
        response
    };
    Ok(response.error_for_status().map_err(reqwest::Error::without_url)?)
}

fn ipfs_download_url(api_url: &str, cid: &str) -> Result<Url> {
    let cid = normalize_ipfs_arg(cid)?;
    if api_url.contains("{cid}") {
        let url = Url::parse(&api_url.replace("{cid}", &cid))?;
        validate_http_scheme(&url)?;
        return Ok(url);
    }

    let mut url = Url::parse(api_url.trim()).context("IPFS API URLが不正です")?;
    validate_http_scheme(&url)?;
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/api/v0/get") {
        let new_path =
            if path.is_empty() { "/api/v0/get".to_string() } else { format!("{path}/api/v0/get") };
        url.set_path(&new_path);
    }
    url.query_pairs_mut()
        .append_pair("arg", &cid)
        .append_pair("archive", "true")
        .append_pair("compress", "true");
    Ok(url)
}

fn normalize_ipfs_arg(value: &str) -> Result<String> {
    let value = value.trim();
    let value = value.strip_prefix("ipfs://").unwrap_or(value);
    let value = value.strip_prefix("/ipfs/").unwrap_or(value);
    let cid = value.split('/').next().unwrap_or_default();
    if !(20..=128).contains(&cid.len()) || !cid.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        bail!("難易度表のIPFS CIDが不正です")
    }
    if value.split('/').any(|part| part == "." || part == "..")
        || value.bytes().any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        bail!("難易度表のIPFSパスが不正です")
    }
    Ok(value.to_string())
}

fn expand_http_api_url(template: &str, md5: &str, sha256: &str) -> Result<Url> {
    anyhow::ensure!(
        crate::config::download_sources::template_supports_hashes(
            template,
            !md5.is_empty(),
            !sha256.is_empty()
        ),
        "HTTP API template requires an unavailable hash"
    );
    let mut expanded = template.trim().to_string();
    let has_placeholder =
        expanded.contains("{md5}") || expanded.contains("{sha256}") || expanded.contains("%s");
    if !has_placeholder {
        bail!("HTTP API URLには {md5}、{sha256}、または %s を含めてください")
    }
    expanded = expanded.replace("{md5}", md5).replace("{sha256}", sha256).replace("%s", md5);
    let url = Url::parse(&expanded).context("HTTP API URLが不正です")?;
    validate_http_scheme(&url)?;
    Ok(url)
}

fn validate_http_scheme(url: &Url) -> Result<()> {
    if matches!(url.scheme(), "http" | "https") {
        Ok(())
    } else {
        bail!("HTTP/HTTPS以外のURLは利用できません")
    }
}

fn response_is_json(response: &Response) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("json"))
}

#[cfg(test)]
fn find_download_url(value: &Value) -> Option<&str> {
    http_response::metadata_download_url(value).ok()
}

fn resolve_http_url(base: &Url, value: &str) -> Result<Url> {
    let url = base.join(value.trim()).context("HTTP APIのダウンロードURLが不正です")?;
    validate_http_scheme(&url)?;
    Ok(url)
}

async fn save_response_controlled(
    response: Response,
    path: &Path,
    control: &DownloadControl,
    hasher: &mut sha2::Sha256,
) -> Result<()> {
    save_response_with_prefix(response, Vec::new(), path, control, hasher).await
}

async fn save_response_with_prefix(
    mut response: Response,
    prefix: Vec<u8>,
    path: &Path,
    control: &DownloadControl,
    hasher: &mut sha2::Sha256,
) -> Result<()> {
    control.set_state(DownloadState::Downloading);
    let content_length = response.content_length();
    control.progress(0, content_length);
    if response.content_length().is_some_and(|length| length > MAX_DOWNLOAD_BYTES) {
        bail!("ダウンロードサイズが上限を超えています")
    }
    let mut file = File::create(path)?;
    let mut total = 0_u64;
    let mut prefix = Some(prefix);
    let mut signature = Vec::new();
    let mut verified = false;
    loop {
        let chunk = if let Some(prefix) = prefix.take() {
            prefix
        } else if let Some(chunk) = response.chunk().await? {
            chunk.to_vec()
        } else {
            break;
        };
        control.check()?;
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_DOWNLOAD_BYTES {
            bail!("ダウンロードサイズが上限を超えています")
        }
        if !verified {
            signature.extend_from_slice(&chunk);
            if signature.len() < 8 {
                continue;
            }
            anyhow::ensure!(
                bmz_song_resource::ArchiveFormat::from_signature(&signature).is_some(),
                "unsupported archive signature (expected ZIP, RAR, 7z, tar.gz or LZH)"
            );
            file.write_all(&signature)?;
            hasher.update(&signature);
            signature.clear();
            verified = true;
        } else {
            file.write_all(&chunk)?;
            hasher.update(&chunk);
        }
        control.progress(total, content_length);
    }
    file.flush()?;
    if total == 0 {
        bail!("ダウンロードしたアーカイブが空です")
    }
    anyhow::ensure!(verified, "archive header is incomplete");
    Ok(())
}

fn extract_archive_controlled(
    archive_path: &Path,
    destination: &Path,
    control: &DownloadControl,
) -> Result<()> {
    crate::song_archive::extract_to(archive_path, destination, &control.archive_control())
}

/// Total backoff before a denied move of the staged download is reported.
const STAGED_RENAME_RETRY_LIMIT: Duration = Duration::from_secs(2);

/// Moves the staged folder or archive to its final name. On Windows a file scanner
/// (for example Defender's real-time protection) opens files right after they are
/// written, and moving their folder is denied until it closes them, so that error
/// is retried until the backoff reaches `retry_limit`. Other errors and other
/// platforms fail at once.
async fn commit_staged(
    staged: &Path,
    final_path: &Path,
    control: &DownloadControl,
    retry_limit: Duration,
) -> Result<()> {
    let mut delay = Duration::from_millis(10);
    let mut waited = Duration::ZERO;
    loop {
        match std::fs::rename(staged, final_path) {
            Err(error)
                if cfg!(windows)
                    && error.kind() == std::io::ErrorKind::PermissionDenied
                    && waited < retry_limit =>
            {
                tokio::time::sleep(delay).await;
                waited += delay;
                delay = (delay * 2).min(Duration::from_millis(250));
                control.check()?;
            }
            result => {
                return result.with_context(|| {
                    format!("取得した譜面を保存できませんでした: {}", final_path.display())
                });
            }
        }
    }
}

#[cfg(test)]
fn extract_tar_gz(archive_path: &Path, destination: &Path) -> Result<()> {
    extract_archive_controlled(archive_path, destination, &DownloadControl::default())
}

fn merge_ipfs_package(package_dir: &Path, destination: &Path) -> Result<()> {
    let entries = std::fs::read_dir(package_dir)?.collect::<std::io::Result<Vec<_>>>()?;
    let source = if entries.len() == 1 && entries[0].file_type()?.is_dir() {
        entries[0].path()
    } else {
        package_dir.to_path_buf()
    };
    merge_directory_contents(&source, destination)?;
    if package_dir.exists() {
        std::fs::remove_dir_all(package_dir)?;
    }
    Ok(())
}

fn merge_directory_contents(source: &Path, destination: &Path) -> Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            std::fs::create_dir_all(&to)?;
            merge_directory_contents(&from, &to)?;
            std::fs::remove_dir(&from)?;
        } else {
            if to.exists() {
                std::fs::remove_file(&to)?;
            }
            std::fs::rename(&from, &to)?;
        }
    }
    Ok(())
}

fn unique_final_dir(root: &Path, title: &str, hash_hint: &str) -> PathBuf {
    let title = sanitize_name(title);
    let hash =
        hash_hint.chars().filter(|ch| ch.is_ascii_alphanumeric()).take(12).collect::<String>();
    let stem = if hash.is_empty() { title } else { format!("{title}-{hash}") };
    root.join(format!("{stem}-{}", unique_stamp()))
}

fn sanitize_name(value: &str) -> String {
    let sanitized = value
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    let sanitized = sanitized.trim().trim_matches('.').trim().chars().take(80).collect::<String>();
    if sanitized.is_empty() { "download".to_string() } else { sanitized }
}

fn unique_stamp() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

struct DownloadCleanup {
    work_dir: PathBuf,
}

impl DownloadCleanup {
    fn new(work_dir: PathBuf) -> Self {
        Self { work_dir }
    }
}

impl Drop for DownloadCleanup {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.work_dir)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.work_dir.display(), "failed to clean private download work directory");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> ChartDownloadMetadata {
        ChartDownloadMetadata {
            mode: None,
            md5: "00112233445566778899aabbccddeeff".to_string(),
            sha256: "11".repeat(32),
            url: "https://example.com/song".to_string(),
            append_url: "https://example.com/diff".to_string(),
            ipfs: "/ipfs/bafybeigdyrzt5sfp7udm7hu76uh7y26nf3ktekzrxql4i5f3u".to_string(),
            append_ipfs: String::new(),
            org_md5: Vec::new(),
        }
    }

    #[test]
    fn disabled_downloads_fall_back_to_browser_urls() {
        let action = choose_missing_chart_action(&ChartDownloadsConfig::default(), &metadata());

        assert_eq!(
            action,
            MissingChartAction::Browser(vec![
                "https://example.com/song".to_string(),
                "https://example.com/diff".to_string()
            ])
        );
    }

    #[test]
    fn unavailable_preset_uses_existing_fallbacks_without_changing_custom_urls() {
        let mut config = ChartDownloadsConfig {
            http_source: crate::config::download_sources::HttpDownloadPreset::Wriggle,
            http_enabled: true,
            ..Default::default()
        };
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata()),
            MissingChartAction::Browser(_)
        ));
        config.http_api_url = "https://custom.test/{md5}".into();
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata()),
            MissingChartAction::Http { api_url, .. } if api_url == config.http_api_url
        ));
        config.http_api_url.clear();
        config.ipfs_enabled = true;
        config.ipfs_api_url = "http://127.0.0.1:5001".into();
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata()),
            MissingChartAction::Ipfs { .. }
        ));
    }

    #[test]
    fn ipfs_has_priority_over_http_and_browser() {
        let config = ChartDownloadsConfig {
            http_keep_archive: false,
            merge_existing: false,
            http_source: Default::default(),
            http_parallelism: 3,
            ipfs_enabled: true,
            ipfs_api_url: "http://127.0.0.1:5001".to_string(),
            http_enabled: true,
            http_api_url: "https://example.com/{md5}".to_string(),
            ..Default::default()
        };

        assert!(matches!(
            choose_missing_chart_action(&config, &metadata()),
            MissingChartAction::Ipfs { .. }
        ));
    }

    #[test]
    fn http_is_used_when_ipfs_has_no_cid() {
        let config = ChartDownloadsConfig {
            http_keep_archive: false,
            merge_existing: false,
            http_source: Default::default(),
            http_parallelism: 3,
            ipfs_enabled: true,
            ipfs_api_url: "http://127.0.0.1:5001".to_string(),
            http_enabled: true,
            http_api_url: "https://example.com/{md5}".to_string(),
            ..Default::default()
        };
        let mut metadata = metadata();
        metadata.ipfs.clear();

        assert!(matches!(
            choose_missing_chart_action(&config, &metadata),
            MissingChartAction::Http { .. }
        ));
    }

    #[test]
    fn http_template_supports_all_placeholders() {
        let url =
            expand_http_api_url("https://example.com/%s?md5={md5}&sha={sha256}", "aabb", "ccdd")
                .unwrap();

        assert_eq!(url.as_str(), "https://example.com/aabb?md5=aabb&sha=ccdd");
    }

    #[test]
    fn sha256_only_charts_require_a_sha256_http_template() {
        use crate::config::download_sources::HttpDownloadPreset;
        let mut metadata = metadata();
        metadata.md5.clear();
        metadata.ipfs.clear();
        let mut config = ChartDownloadsConfig {
            http_enabled: true,
            http_api_url: "https://api.test/{sha256}".into(),
            ..Default::default()
        };
        assert!(
            matches!(choose_missing_chart_action(&config, &metadata), MissingChartAction::Http { md5, .. } if md5.is_empty())
        );
        config.http_api_url.clear();
        config.http_source = HttpDownloadPreset::Ginger;
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata),
            MissingChartAction::Browser(_)
        ));
        metadata.md5 = "../not-a-hash".into();
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata),
            MissingChartAction::Browser(_)
        ));
        config.http_enabled = false;
        config.http_api_url = "https://api.test/{sha256}".into();
        assert!(matches!(
            choose_missing_chart_action(&config, &metadata),
            MissingChartAction::Browser(_)
        ));
    }

    #[test]
    fn ipfs_base_url_builds_kubo_get_endpoint() {
        let url = ipfs_download_url(
            "http://127.0.0.1:5001/",
            "/ipfs/bafybeigdyrzt5sfp7udm7hu76uh7y26nf3ktekzrxql4i5f3u",
        )
        .unwrap();

        assert_eq!(url.path(), "/api/v0/get");
        assert!(url.query().unwrap().contains("archive=true"));
        assert!(url.query().unwrap().contains("compress=true"));
    }

    #[tokio::test]
    async fn ipfs_rpc_retries_only_method_rejections_and_preserves_templates() {
        use std::io::{Read, Write};
        for (template, statuses, expected) in [
            (false, vec![200], vec!["GET"]),
            (false, vec![405, 200], vec!["GET", "POST"]),
            (true, vec![405], vec!["GET"]),
            (false, vec![500], vec!["GET"]),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let final_status = *statuses.last().unwrap();
            let server = std::thread::spawn(move || {
                let mut requests = Vec::new();
                for status in statuses {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut request = Vec::new();
                    let mut byte = [0];
                    while !request.ends_with(b"\r\n\r\n") {
                        assert_eq!(stream.read(&mut byte).unwrap(), 1);
                        request.push(byte[0]);
                    }
                    requests.push(
                        String::from_utf8(request).unwrap().lines().next().unwrap().to_string(),
                    );
                    write!(stream, "HTTP/1.1 {status} Response\r\nContent-Length: 7\r\nConnection: close\r\n\r\narchive").unwrap();
                }
                requests
            });
            let api = if template {
                format!("http://{address}/custom/{{cid}}")
            } else {
                format!("http://{address}")
            };
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap();
            let initial = ipfs_download_url(&api, &metadata().ipfs).unwrap();
            let network = network::DownloadResolver::new(
                &initial,
                Arc::new(network::SystemResolver),
                Duration::from_secs(3),
            )
            .await
            .unwrap();
            let result = request_ipfs_archive(&client, &network, &api, &metadata().ipfs).await;
            if final_status == 200 {
                assert_eq!(result.unwrap().text().await.unwrap(), "archive");
            } else {
                assert_eq!(
                    result
                        .unwrap_err()
                        .downcast_ref::<reqwest::Error>()
                        .unwrap()
                        .status()
                        .unwrap()
                        .as_u16(),
                    final_status
                );
            }
            let requests = server.join().unwrap();
            assert_eq!(
                requests
                    .iter()
                    .map(|line| line.split_whitespace().next().unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
            if !template {
                assert!(requests.iter().all(|line| line.contains("/api/v0/get?arg=")
                    && line.contains("archive=true")
                    && line.contains("compress=true")));
            }
        }
    }

    #[test]
    fn ginger_and_konmai_json_shapes_resolve_download_urls() {
        let ginger = serde_json::json!({"downloadURL": "https://cdn.example/song.7z"});
        let konmai = serde_json::json!({"data": {"song_url": "https://cdn.example/song.7z"}});

        assert_eq!(find_download_url(&ginger), Some("https://cdn.example/song.7z"));
        assert_eq!(find_download_url(&konmai), Some("https://cdn.example/song.7z"));
    }

    #[test]
    fn browser_urls_reject_non_http_and_duplicates() {
        let values = vec![
            "javascript:alert(1)".to_string(),
            "https://example.com".to_string(),
            "https://example.com".to_string(),
        ];

        assert_eq!(validated_browser_urls(&values), vec!["https://example.com"]);
    }

    #[tokio::test]
    async fn batch_download_continues_after_each_failed_request() {
        let requests = ["First", "Second"]
            .into_iter()
            .map(|title| ChartDownloadRequest {
                keep_archive: false,
                merge: Default::default(),
                request_id: 0,
                identity: ChartDownloadIdentity::default(),
                action: MissingChartAction::Unavailable,
                title: title.to_string(),
                save_dir: PathBuf::new(),
            })
            .collect();

        let result = download_charts(requests).await;

        assert!(result.completed.is_empty());
        assert_eq!(
            result.failures.iter().map(|failure| failure.title.as_str()).collect::<Vec<_>>(),
            ["First", "Second"]
        );
    }

    #[test]
    fn saved_directory_name_removes_platform_separators() {
        assert_eq!(sanitize_name("A/B:C*D?"), "A_B_C_D_");
        assert_eq!(sanitize_name("..."), "download");
    }

    #[test]
    fn tar_gz_extracts_regular_files_under_destination() {
        let root = std::env::temp_dir().join(format!("bmz-download-test-{}", unique_stamp()));
        let archive_path = root.join("song.tar.gz");
        let destination = root.join("out");
        std::fs::create_dir_all(&root).unwrap();
        let file = File::create(&archive_path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "cid/song/test.bms", &b"BMS"[..]).unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();

        extract_tar_gz(&archive_path, &destination).unwrap();

        assert_eq!(std::fs::read(destination.join("cid/song/test.bms")).unwrap(), b"BMS");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tar_gz_rejects_symbolic_links() {
        let root = std::env::temp_dir().join(format!("bmz-download-test-{}", unique_stamp()));
        let archive_path = root.join("song.tar.gz");
        let destination = root.join("out");
        std::fs::create_dir_all(&root).unwrap();
        let file = File::create(&archive_path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("../outside").unwrap();
        header.set_cksum();
        builder.append_data(&mut header, "unsafe-link", std::io::empty()).unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();

        assert!(extract_tar_gz(&archive_path, &destination).is_err());
        assert!(!root.join("outside").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ipfs_package_wrapper_is_flattened_before_final_save() {
        let root = std::env::temp_dir().join(format!("bmz-download-test-{}", unique_stamp()));
        let package = root.join(".package-0");
        let wrapped = package.join("bafy-test/song");
        std::fs::create_dir_all(&wrapped).unwrap();
        std::fs::write(wrapped.join("test.bms"), b"BMS").unwrap();

        merge_ipfs_package(&package, &root).unwrap();

        assert_eq!(std::fs::read(root.join("song/test.bms")).unwrap(), b"BMS");
        assert!(!package.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
