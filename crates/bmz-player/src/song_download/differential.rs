use super::*;
use crate::song_merge::{self, candidates, operations};
use crate::storage::library_db::LibraryDatabase;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct MergeDownload {
    pub mode: Option<String>,
    pub database: Option<PathBuf>,
    pub prefer_roots: Vec<PathBuf>,
    pub org_md5: Vec<String>,
    pub append_url: String,
    pub append_ipfs: String,
}

impl MergeDownload {
    pub fn from_metadata(m: &ChartDownloadMetadata) -> Self {
        Self {
            mode: m.mode.clone(),
            database: None,
            prefer_roots: Vec::new(),
            org_md5: m.org_md5.clone(),
            append_url: m.append_url.clone(),
            append_ipfs: m.append_ipfs.clone(),
        }
    }
    pub(super) fn enabled(&self, r: &ChartDownloadRequest) -> bool {
        self.database.is_some() && !r.keeps_archive()
    }
}

fn context(
    request: &ChartDownloadRequest,
) -> Result<(LibraryDatabase, Vec<crate::config::app_config::PathEntry>)> {
    let db = LibraryDatabase::open_read_only(
        request.merge.database.as_deref().context("missing library database")?,
    )?;
    let roots = db.configured_song_roots()?.unwrap_or_default();
    Ok((db, roots))
}

fn package_root(staging: &Path) -> Result<Option<PathBuf>> {
    let mut root = staging.to_owned();
    loop {
        let entries = std::fs::read_dir(&root)?.collect::<std::io::Result<Vec<_>>>()?;
        if entries.iter().any(|e| song_merge::is_chart(&e.path())) {
            return Ok(Some(root));
        }
        if entries.len() != 1 || !entries[0].file_type()?.is_dir() {
            return Ok(None);
        }
        root = entries[0].path();
    }
}

pub(crate) fn plan_package(
    db: &LibraryDatabase,
    roots: &[crate::config::app_config::PathEntry],
    identity: &ChartDownloadIdentity,
    org_md5: &[String],
    staging: &Path,
    prefer_roots: &[PathBuf],
) -> Result<song_merge::MergePlan> {
    let src = package_root(staging)?.context("cannot identify a single song folder in package")?;
    let requested =
        requested_name(&src, identity)?.context("requested chart hash absent from package")?;
    song_merge::plan_routes(
        &src,
        song_merge::Routing::Download { requested: &requested, parents: org_md5 },
        db,
        roots,
        prefer_roots,
    )
}

fn requested_name(src: &Path, identity: &ChartDownloadIdentity) -> Result<Option<PathBuf>> {
    let mut requested = None;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && song_merge::is_chart(&entry.path()) {
            let id = bmz_chart::hash::compute_chart_identity(&std::fs::read(entry.path())?);
            if identity.overlaps(&ChartDownloadIdentity {
                md5: Some(id.file_md5),
                sha256: Some(id.file_sha256),
            }) {
                requested = Some(PathBuf::from(entry.file_name()));
                break;
            }
        }
    }
    Ok(requested)
}

/// A service may return only an append chart even at its full-package URL.
pub(super) fn validate_separate(request: &ChartDownloadRequest, staging: &Path) -> Result<()> {
    if !request
        .merge
        .org_md5
        .iter()
        .any(|md5| crate::storage::common::hex_to_hash::<16>(md5).is_ok())
    {
        return Ok(());
    }
    let Ok((db, _)) = context(request) else { return Ok(()) };
    let Some(root) = package_root(staging)? else { return Ok(()) };
    // An archive may wrap the song in one directory. Deeper charts can have a different asset root.
    if root != staging && root.parent() != Some(staging) {
        return Ok(());
    }
    let Some(name) = requested_name(&root, &request.identity)? else { return Ok(()) };
    song_merge::check_separate_append_audio(&root, &name, &db)
}
pub(super) fn install(
    request: &ChartDownloadRequest,
    staging: &Path,
    control: &DownloadControl,
) -> Result<Option<ChartDownloadResult>> {
    let Some(database) = request.merge.database.as_deref() else { return Ok(None) };
    let (db, roots, _lock) = match context(request)
        .and_then(|(db, roots)| Ok((db, roots, operations::lock(database)?)))
    {
        Ok(context) => context,
        Err(error) if request.only_difference() => {
            return Err(error.context("cannot verify base folder"));
        }
        Err(error) => {
            tracing::info!(%error, "song merge library unavailable");
            return Ok(None);
        }
    };
    let planned = plan_package(
        &db,
        &roots,
        &request.identity,
        &request.merge.org_md5,
        staging,
        &request.merge.prefer_roots,
    )
    .and_then(|plan| {
        plan.ready().with_context(|| {
            format!(
                "cannot install difference in {}",
                crate::paths::display_library_path(&plan.destination)
            )
        })?;
        Ok(plan)
    });
    let plan = match planned {
        Ok(plan) => plan,
        Err(error) if request.only_difference() => return Err(error),
        Err(error) => {
            tracing::info!(reason = %format!("{error:#}"), "song merge skipped");
            return Ok(None);
        }
    };
    let requested_held = plan.destination == plan.source;
    anyhow::ensure!(
        !requested_held || !request.only_difference(),
        "requested difference has no verified destination"
    );
    control.check()?;
    let mut writer = LibraryDatabase::open(database)?;
    let residual = operations::prepare_residual(&plan, &request.save_dir)?;
    operations::publish_routes(&plan, &mut writer).context("publishing chart routes")?;
    let residual = residual
        .map(|prepared| {
            prepared.publish(&mut writer, &roots, |db, dir| {
                if plan.left_in_source.keys().any(|p| song_merge::is_chart(p)) {
                    // An unrelated retained chart may be unreadable. Verify the requested file itself.
                    operations::scan_folder(db, dir).with_context(|| {
                        format!("retained package: {}", crate::paths::display_library_path(dir))
                    })?;
                    if requested_held {
                        let name = requested_name(dir, &request.identity)?
                            .context("requested chart missing from retained package")?;
                        let id = db
                            .chart_id_by_chart_file_path(&dir.join(name))?
                            .context("requested chart not registered")?;
                        anyhow::ensure!(
                            db.list_charts_by_ids(&[id])?.iter().any(|chart| request
                                .identity
                                .overlaps(&ChartDownloadIdentity {
                                    md5: Some(chart.md5),
                                    sha256: Some(chart.sha256)
                                })),
                            "requested chart registration differs"
                        );
                    }
                }
                Ok(())
            })
        })
        .transpose()?;
    let dst = if requested_held {
        residual.as_ref().context("missing retained package")?
    } else {
        &plan.destination
    };
    let scan_path = PathBuf::from(crate::paths::normalize_library_path(&dst.to_string_lossy()));
    let root_dir = if requested_held {
        request.save_dir.clone()
    } else {
        roots
            .iter()
            .find(|r| candidates::within(dst, std::slice::from_ref(r)))
            .context("destination root disappeared")?
            .path
            .clone()
            .into()
    };
    Ok(Some(ChartDownloadResult {
        residual_path: residual,
        archive_cache_key: None,
        archive_sha256: None,
        request_id: request.request_id,
        identity: request.identity.clone(),
        source: match request.action {
            MissingChartAction::Ipfs { .. } => ChartDownloadSource::Ipfs,
            _ => ChartDownloadSource::Http,
        },
        root_dir,
        scan_path,
    }))
}

pub(super) async fn try_difference(
    request: &ChartDownloadRequest,
    network: &network::DownloadResolver,
    client: &reqwest::Client,
    services: &DownloadServices,
    control: &DownloadControl,
    work: &Path,
) -> Result<Option<ChartDownloadResult>> {
    if request.merge.org_md5.is_empty() {
        return Ok(None);
    }
    let parents = context(request)
        .and_then(|(db, roots)| candidates::destinations(&db, &roots, &request.merge.org_md5, &[]));
    if matches!(request.action, MissingChartAction::HttpDifference { .. }) {
        let dirs = parents?;
        anyhow::ensure!(
            dirs.len() == 1 || (!dirs.is_empty() && !request.merge.prefer_roots.is_empty()),
            "{} matching base folders: {}",
            dirs.len(),
            dirs.iter()
                .map(|p| crate::paths::display_library_path(p))
                .collect::<Vec<_>>()
                .join(", ")
        );
    } else if !parents.is_ok_and(|dirs| {
        dirs.len() == 1 || (!dirs.is_empty() && !request.merge.prefer_roots.is_empty())
    }) {
        return Ok(None);
    }
    let mut http_sources = Vec::new();
    match &request.action {
        MissingChartAction::Ipfs { .. } if !request.merge.append_ipfs.is_empty() => {
            http_sources.push(None)
        }
        MissingChartAction::HttpDifference { url } => http_sources.push(Some((url.clone(), false))),
        MissingChartAction::Http { api_url, md5, .. } => {
            if !request.merge.append_url.is_empty() {
                http_sources.push(Some((request.merge.append_url.clone(), false)));
            }
            if api_url == crate::config::download_sources::HttpDownloadPreset::Konmai.api_url()
                && !md5.is_empty()
            {
                http_sources
                    .push(Some((format!("https://bms.alvorna.com/api/preview?md5={md5}"), true)));
            }
        }
        _ => {}
    }
    for source in http_sources {
        let temp = tempfile::Builder::new().prefix("diff-").tempdir_in(work)?;
        let fetch = async {
            let (response, hint) = if let Some((url, konmai)) = source {
                let url = Url::parse(&url)?;
                validate_http_scheme(&url)?;
                let public = network::DownloadResolver::public(&url, services).await?;
                let http = download_client(&public, services)?;
                let mut hint = extension(url.path());
                if konmai && let MissingChartAction::Http { api_url, md5, sha256 } = &request.action
                {
                    let metadata = network
                        .request(
                            client,
                            reqwest::Method::GET,
                            expand_http_api_url(api_url, md5, sha256)?,
                        )
                        .await?
                        .error_for_status()?;
                    let json = http_response::read_metadata(metadata).await?;
                    hint = json
                        .pointer("/data/chart_name")
                        .and_then(Value::as_str)
                        .and_then(extension);
                }
                let response =
                    public.request(&http, reqwest::Method::GET, url).await?.error_for_status()?;
                let hint = hint.or_else(|| extension(response.url().path()));
                (response, hint)
            } else if let MissingChartAction::Ipfs { api_url, .. } = &request.action {
                (
                    request_ipfs_archive(client, network, api_url, &request.merge.append_ipfs)
                        .await?,
                    extension(&request.merge.append_ipfs),
                )
            } else {
                return Ok(None);
            };
            unpack_difference(request, response, hint.as_deref(), services, control, temp.path())
                .await
        }
        .await;
        control.check()?;
        match fetch {
            Ok(Some(folder)) => {
                if let Some(result) = install(request, &folder, control)? {
                    return Ok(Some(result));
                }
            }
            Ok(None) if matches!(request.action, MissingChartAction::HttpDifference { .. }) => {
                bail!("difference did not contain the requested chart in a recognized format")
            }
            Ok(None) => {}
            Err(error) if matches!(request.action, MissingChartAction::HttpDifference { .. }) => {
                return Err(error);
            }
            Err(error) => {
                tracing::info!(reason=%manager::sanitized_download_error(&error), "differential fetch unavailable")
            }
        }
    }
    Ok(None)
}

fn extension(path: &str) -> Option<String> {
    Path::new(path).extension()?.to_str().map(str::to_ascii_lowercase)
}

async fn unpack_difference(
    request: &ChartDownloadRequest,
    mut response: Response,
    extension: Option<&str>,
    services: &DownloadServices,
    control: &DownloadControl,
    work: &Path,
) -> Result<Option<PathBuf>> {
    let length = response.content_length();
    anyhow::ensure!(
        length.is_none_or(|n| n <= MAX_DOWNLOAD_BYTES),
        "difference exceeds download limit"
    );
    control.set_state(DownloadState::Downloading);
    let payload = work.join("payload");
    let mut file = File::create(&payload)?;
    let mut count = 0;
    while let Some(chunk) = response.chunk().await? {
        control.check()?;
        count += chunk.len() as u64;
        anyhow::ensure!(count <= MAX_DOWNLOAD_BYTES, "difference exceeds download limit");
        file.write_all(&chunk)?;
        control.progress(count, length);
    }
    drop(file);
    let dir = work.join("files");
    std::fs::create_dir(&dir)?;
    if crate::song_archive::detect_format(&payload).is_ok() {
        let _permit = services.extraction.acquire().await?;
        control.set_state(DownloadState::Extracting);
        extract_archive_controlled(&payload, &dir, control)?;
        // IPFS /get wraps individual loose files using their CID as the name.
        if let Some(root) = package_root(&dir)? {
            return Ok(Some(root));
        }
        let mut entries = std::fs::read_dir(&dir)?;
        if let Some(entry) = entries.next().transpose()?
            && entries.next().is_none()
            && entry.file_type()?.is_file()
        {
            return raw_chart(request, &entry.path(), &dir, extension);
        }
        return Ok(None);
    }
    raw_chart(request, &payload, &dir, extension)
}

fn raw_chart(
    request: &ChartDownloadRequest,
    payload: &Path,
    dir: &Path,
    extension: Option<&str>,
) -> Result<Option<PathBuf>> {
    anyhow::ensure!(payload.metadata()?.len() <= 64 * 1024 * 1024, "loose chart exceeds limit");
    let bytes = std::fs::read(payload)?;
    let id = bmz_chart::hash::compute_chart_identity(&bytes);
    if !request
        .identity
        .overlaps(&ChartDownloadIdentity { sha256: Some(id.file_sha256), md5: Some(id.file_md5) })
    {
        return Ok(None);
    }
    let ext = match extension {
        Some(s @ ("bms" | "bme" | "bml" | "bmc" | "bmson" | "pms")) => s,
        _ if serde_json::from_slice::<Value>(&bytes).is_ok() => "bmson",
        _ if request.merge.mode.as_deref() == Some("9K") => "pms",
        _ if matches!(request.merge.mode.as_deref(), Some("5K" | "7K" | "10K" | "14K")) => "bms",
        _ => return Ok(None),
    };
    let name = format!("{}.{}", crate::storage::common::hash_to_hex(&id.file_sha256), ext);
    std::fs::rename(payload, dir.join(name))?;
    Ok(Some(dir.to_owned()))
}
