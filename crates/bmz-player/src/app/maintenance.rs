use super::*;

fn select_maintenance_allowed(
    first_frame_startup_completed: bool,
    deferred_boot_pending: bool,
    view_state: AppViewState,
) -> bool {
    first_frame_startup_completed
        && !deferred_boot_pending
        && matches!(view_state, AppViewState::Select)
}

impl WinitApp {
    /// DB・filesystem・maintenance network処理を開始/反映してよい静かなシーン。
    ///
    /// 初回描画前とCLI直接起動待ちは見かけ上Selectでも直後にDecide/Playへ遷移するため、
    /// maintenanceを開始しない。コースの中間Resultを含むResultも次のSelectまで保留する。
    pub(super) fn select_maintenance_allowed(&self) -> bool {
        self.jobs.profile_change.is_none()
            && select_maintenance_allowed(
                self.first_frame_startup_completed,
                self.deferred_boot.is_some(),
                self.view_state(),
            )
    }

    /// network worker群へSelect実行許可を同期する。
    pub(super) fn sync_select_maintenance_gate(&self) {
        self.jobs.song_scan.pause.set_paused(!self.select_maintenance_allowed());
        if !self.select_maintenance_allowed() {
            if let Some(progress) = &self.jobs.updates.progress {
                progress.paused.store(true, Ordering::Relaxed);
                progress.cancel.store(true, Ordering::Relaxed);
            }
            crate::update::sparkle::pause();
        }
        if let Some(worker) = &self.jobs.ir_sync {
            let lr2 = self.boot.profile_config.play.rule_mode == bmz_gameplay::rule::RuleMode::Lr2;
            worker.lr2_rule.send_if_modified(|current| std::mem::replace(current, lr2) != lr2);
        }
        self.jobs.maintenance_select_tx.send_if_modified(|allowed| {
            let next = self.select_maintenance_allowed();
            if *allowed == next {
                false
            } else {
                *allowed = next;
                true
            }
        });
    }

    /// Select中だけmaintenance workerの完了をDB/UIへ反映し、queued jobを開始する。
    pub(super) fn poll_select_maintenance(&mut self) {
        self.poll_profile_change();
        // Transfer workers continue through Play/Result. Library registration
        // remains serialized by the existing Select maintenance gate.
        self.jobs.chart_downloads.poll(self.boot.app_config.downloads.http_parallelism as usize);
        self.sync_select_maintenance_gate();
        if !self.select_maintenance_allowed() {
            return;
        }

        // Play中にIR設定が変わった場合、旧identityのqueued fetchを始める前に
        // cache世代を切り替える。
        self.reconcile_rian_table_identity();

        self.poll_pending_table_store();

        // 完了済み結果を先に反映する。channelはSelect外ではpollしないため、
        // workerがPlay中に完了しても新しい保存・一覧要求はここまで遅延される。
        // 既にSelect中に開始したtransactionはworker上で完了する。
        self.poll_pending_table_fetch();
        self.poll_pending_rian_table_fetch();
        self.poll_pending_chart_download();
        self.poll_bulk_download_plan();
        self.poll_pending_song_scan();
        self.poll_pending_replay_import();
        self.poll_import_deletion();
        self.poll_ir_manual();
        self.poll_pending_update_check();
        self.poll_pending_update_download();
        self.poll_update_handoff();
        self.poll_sparkle_update();
        self.poll_pending_rival_sync();
        self.poll_pending_course_link_repair();

        self.start_startup_course_link_repair_after_first_frame();
        self.start_startup_table_fetch_after_first_frame();
        self.start_startup_rival_sync_after_first_frame();
        if self.smoke.first_present_logged && std::mem::take(&mut self.boot.deferred_startup_scan) {
            self.spawn_song_scan_with_scope(
                Vec::new(),
                false,
                "startup rescan".into(),
                SongScanScope::Startup,
            );
        }
        self.start_queued_table_fetch_if_idle();
        self.start_queued_rian_table_fetch_if_idle();
        self.maybe_start_periodic_rian_table_fetch();
        self.start_queued_song_scan_if_idle();
        self.start_queued_update_check_if_idle();
    }

    pub(super) fn start_queued_song_scan_if_idle(&mut self) {
        // Scan and table store are both long library.db writers on their own
        // connections. Serialize them so neither waits on the other's write lock
        // and fails after rusqlite's 5 s busy timeout.
        if !self.select_maintenance_allowed() || self.jobs.table_fetch.pending_store.is_some() {
            return;
        }
        if let Some(request) = self.jobs.song_scan.take_ready(Instant::now()) {
            self.start_song_scan(request);
        }
    }

    pub(super) fn start_queued_update_check_if_idle(&mut self) {
        if self.jobs.updates.pending_check.is_some() {
            return;
        }
        if let Some((label, report_up_to_date)) = self.jobs.updates.queued_check.take() {
            self.spawn_update_check(label, report_up_to_date);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintenance_policy_allows_only_stable_select() {
        assert!(select_maintenance_allowed(true, false, AppViewState::Select));
        assert!(!select_maintenance_allowed(false, false, AppViewState::Select));
        assert!(!select_maintenance_allowed(true, true, AppViewState::Select));
        assert!(!select_maintenance_allowed(true, false, AppViewState::Decide));
        assert!(!select_maintenance_allowed(true, false, AppViewState::Play));
        assert!(!select_maintenance_allowed(true, false, AppViewState::Result));
    }
}
