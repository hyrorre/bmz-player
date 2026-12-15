use super::*;
use bmz_render::snapshot::{DifficultyTableMembership, DifficultyTableMemberships};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ChartTableHashes {
    pub(super) sha256: Option<[u8; 32]>,
    pub(super) md5: Option<[u8; 16]>,
}

impl From<&bmz_core::chart::ChartIdentity> for ChartTableHashes {
    fn from(identity: &bmz_core::chart::ChartIdentity) -> Self {
        Self { sha256: Some(identity.file_sha256), md5: Some(identity.file_md5) }
    }
}

impl ChartTableHashes {
    pub(super) fn from_snapshot(snapshot: &RenderSnapshot) -> Self {
        Self { sha256: snapshot.chart_sha256, md5: snapshot.chart_md5 }
    }
}

pub(super) struct SelectedChartDifficultyTables {
    hashes: ChartTableHashes,
    enabled_sources: Vec<String>,
    account: Option<RianTableIdentity>,
    state: SelectedMemberships,
}

enum SelectedMemberships {
    Loaded(DifficultyTableMemberships),
    RetryAt(Instant),
}

/// Inputs other than the chart that decide which memberships a lookup returns.
#[derive(Clone, Default, PartialEq, Eq)]
struct MembershipSources {
    enabled_sources: Vec<String>,
    account: Option<RianTableIdentity>,
    /// Bumped whenever stored tables change, including a refetch of the same source.
    revision: u64,
}

impl MembershipSources {
    fn current(boot: &BootstrappedApp, revision: u64) -> Self {
        Self {
            enabled_sources: table_source_order(&boot.app_config),
            account: RianTableIdentity::from_ir_config(&boot.profile_config.ir),
            revision,
        }
    }

    fn is_current(&self, boot: &BootstrappedApp, revision: u64) -> bool {
        self.revision == revision
            && self.account == RianTableIdentity::from_ir_config(&boot.profile_config.ir)
            && self
                .enabled_sources
                .iter()
                .map(String::as_str)
                .eq(super::select_support::enabled_table_source_urls(&boot.app_config))
    }
}

#[derive(Default)]
pub(super) struct PlayDifficultyTables {
    hashes: ChartTableHashes,
    /// Boxed to keep `WinitApp` within its stack size budget.
    sources: Box<MembershipSources>,
    pub(super) memberships: DifficultyTableMemberships,
}

impl PlayDifficultyTables {
    fn capture(boot: &BootstrappedApp, hashes: ChartTableHashes, revision: u64) -> Self {
        let sources = MembershipSources::current(boot, revision);
        let memberships = if hashes == ChartTableHashes::default() {
            DifficultyTableMemberships::EMPTY
        } else {
            boot.with_primary_library(|db| {
                load_memberships(
                    db,
                    hashes,
                    &sources.enabled_sources,
                    sources.account.as_ref().map(RianTableIdentity::source_prefix),
                )
            })
            .unwrap_or_default()
        };
        Self { hashes, sources: Box::new(sources), memberships }
    }

    /// Whether this capture still answers a lookup for `hashes` with the current tables,
    /// enabled sources and IR account.
    fn is_current(&self, boot: &BootstrappedApp, hashes: ChartTableHashes, revision: u64) -> bool {
        self.hashes == hashes && self.sources.is_current(boot, revision)
    }

    pub(super) fn for_result(
        &self,
        hashes: ChartTableHashes,
        in_course: bool,
    ) -> DifficultyTableMemberships {
        if in_course || self.hashes != hashes {
            return DifficultyTableMemberships::EMPTY;
        }
        self.memberships.clone()
    }
}

impl WinitApp {
    pub(super) fn selected_difficulty_table_memberships(
        &self,
        selected: Option<&SelectItem>,
    ) -> DifficultyTableMemberships {
        let mut cached = self.select.difficulty_table_memberships.borrow_mut();
        select_memberships(&self.boot, &mut cached, selected)
    }

    /// Loads the memberships for a new Play stage.
    pub(super) fn capture_play_difficulty_tables(&mut self, hashes: ChartTableHashes) {
        self.play.difficulty_table_memberships = PlayDifficultyTables::capture(
            &self.boot,
            hashes,
            self.select.difficulty_table_revision,
        );
    }

    /// Reloads the Play memberships only when the chart, the stored tables, the enabled
    /// sources or the IR account changed since the last capture.
    pub(super) fn refresh_play_difficulty_tables(&mut self, hashes: ChartTableHashes) {
        if !self.play.difficulty_table_memberships.is_current(
            &self.boot,
            hashes,
            self.select.difficulty_table_revision,
        ) {
            self.capture_play_difficulty_tables(hashes);
        }
    }

    /// Drops every cached membership after the stored difficulty tables change.
    pub(super) fn invalidate_difficulty_table_memberships(&mut self) {
        *self.select.difficulty_table_memberships.get_mut() = None;
        self.select.difficulty_table_revision =
            self.select.difficulty_table_revision.wrapping_add(1);
    }
}

pub(super) fn decide_memberships(
    boot: &BootstrappedApp,
    hashes: ChartTableHashes,
    in_course: bool,
) -> DifficultyTableMemberships {
    if in_course { DifficultyTableMemberships::EMPTY } else { chart_memberships(boot, hashes) }
}

fn select_memberships(
    boot: &BootstrappedApp,
    cached: &mut Option<SelectedChartDifficultyTables>,
    selected: Option<&SelectItem>,
) -> DifficultyTableMemberships {
    let Some(SelectItem::Chart(row)) = selected else {
        return DifficultyTableMemberships::EMPTY;
    };
    let hashes = ChartTableHashes { sha256: row.score_sha256(), md5: row.score_md5() };
    if hashes == ChartTableHashes::default() {
        return DifficultyTableMemberships::EMPTY;
    }
    let account = RianTableIdentity::from_ir_config(&boot.profile_config.ir);
    if let Some(cached) = cached
        && cached.hashes == hashes
        && cached.account == account
        && cached
            .enabled_sources
            .iter()
            .map(String::as_str)
            .eq(super::select_support::enabled_table_source_urls(&boot.app_config))
    {
        match &cached.state {
            SelectedMemberships::Loaded(memberships) => return memberships.clone(),
            SelectedMemberships::RetryAt(retry_at) if Instant::now() < *retry_at => {
                return DifficultyTableMemberships::EMPTY;
            }
            SelectedMemberships::RetryAt(_) => {}
        }
    }

    let enabled_sources = table_source_order(&boot.app_config);
    let (state, memberships) = match load_memberships(
        &boot.library_db,
        hashes,
        &enabled_sources,
        account.as_ref().map(RianTableIdentity::source_prefix),
    ) {
        Ok(memberships) => (SelectedMemberships::Loaded(memberships.clone()), memberships),
        Err(_) => (
            SelectedMemberships::RetryAt(Instant::now() + Duration::from_secs(1)),
            DifficultyTableMemberships::EMPTY,
        ),
    };
    *cached = Some(SelectedChartDifficultyTables { hashes, enabled_sources, account, state });
    memberships
}

fn chart_memberships(
    boot: &BootstrappedApp,
    hashes: ChartTableHashes,
) -> DifficultyTableMemberships {
    if hashes == ChartTableHashes::default() {
        return DifficultyTableMemberships::EMPTY;
    }
    load_memberships(
        &boot.library_db,
        hashes,
        &table_source_order(&boot.app_config),
        RianTableIdentity::from_ir_config(&boot.profile_config.ir)
            .as_ref()
            .map(RianTableIdentity::source_prefix),
    )
    .unwrap_or_default()
}

pub(crate) fn load_memberships(
    db: &LibraryDatabase,
    hashes: ChartTableHashes,
    enabled_sources: &[String],
    account_source_prefix: Option<&str>,
) -> anyhow::Result<DifficultyTableMemberships> {
    let entries = db
        .list_difficulty_table_memberships(
            hashes.sha256,
            hashes.md5,
            enabled_sources,
            account_source_prefix,
        )
        .inspect_err(|error| {
            tracing::warn!(%error, "failed to load difficulty table memberships");
        })?;
    Ok(DifficultyTableMemberships::new(
        entries
            .into_iter()
            .map(|entry| DifficultyTableMembership {
                symbol: entry.table_symbol,
                level: entry.level,
                name: entry.table_name,
                source_url: entry.source_url,
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests;
