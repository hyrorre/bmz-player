use super::*;

fn ranking_session(config: &IrConfig) -> Option<RankingSession> {
    crate::ir::provider_key::primary_provider_config(config).and_then(RankingSession::for_provider)
}

impl SelectIrRanking {
    fn update_context(&mut self, ir_config: &IrConfig, context: &str) {
        let session = ranking_session(ir_config);
        if self.bms_ir_session != session || (session.is_none() && self.context != context) {
            self.clear();
            self.bms_ir_session = session;
        }
        if self.context != context {
            // BMS-IR has per-entry filters. Keep its cooldowns across cursor moves,
            // including course changes where the context contains the course hash.
            self.context = context.to_string();
            self.pending = None;
            self.course_pending = None;
        }
        // Record failures while the cursor is on another kind of row, so the
        // cooldown is already running when the player comes back.
        self.drain_chart_fetches();
        self.drain_course_fetches();
    }

    fn chart_key(&self, sha256: [u8; 32], filter: BmsIrChartFilter) -> ChartFetchKey {
        ChartFetchKey { sha256, bms_ir_filter: self.bms_ir_session.as_ref().map(|_| filter) }
    }

    fn retry_delay(&self, error: &anyhow::Error) -> Option<Duration> {
        self.bms_ir_session.as_ref()?;
        crate::ir::bms_ir::ranking_retry_delay(error)
    }

    pub(crate) fn matches_library_ranking(
        &self,
        config: &IrConfig,
        chart: &crate::storage::library_db::ChartListItem,
        key: ScoreKey,
        conversion: crate::config::profile_config::KeyModeConversionConfig,
    ) -> bool {
        let Some(total_notes) = crate::ir::ranking::library_total_notes(
            chart,
            key.ln_policy,
            key.double_option,
            conversion,
        ) else {
            return false;
        };
        let filter = BmsIrChartFilter {
            md5: Some(chart.md5),
            total_notes: Some(total_notes),
            ln_policy: key.ln_policy,
            double_option: key.double_option,
            rule_mode: key.rule_mode,
        };
        self.bms_ir_session == ranking_session(config)
            && self
                .cache
                .get(&chart.sha256)
                .is_some_and(|entry| entry.bms_ir_filter == Some(filter))
    }

    /// 選択中のrianIRライバルだけを全曲キャッシュする。切り替え直後は
    /// network.db の値をワーカーから受け取り、通信更新は起動中の取得条件ごとに1回だけ実行する。
    pub fn update_rival(&mut self, target: Option<SelectRivalFetchTarget>, profile_root: &Path) {
        if self.active_rival != target {
            // A cursor move may only change the scoring rule. Keep other rules
            // for visible rows, never another account's or provider's scores.
            let rule_switch = self
                .active_rival
                .as_ref()
                .zip(target.as_ref())
                .is_some_and(|(a, b)| a.same_rival_other_rule(b));
            if !rule_switch {
                self.active_rival_scores.clear();
            }
            self.active_rival = target.clone();
            self.rival_disk_state = if target
                .as_ref()
                .is_some_and(|t| !self.active_rival_scores.contains_key(&t.rule_mode))
            {
                RivalDiskState::Pending
            } else {
                RivalDiskState::Idle
            };
            self.rival_pending = target
                .as_ref()
                .filter(|target| {
                    !self.rival_fetched_this_session.contains(&SelectRivalFetchKey::from(*target))
                })
                .map(|_| Instant::now());
        }
        while let Ok((result_target, requested_at, result)) = self.rival_receiver.try_recv() {
            if self.rival_in_flight.as_ref().is_some_and(|(target, _)| target == &result_target) {
                self.rival_in_flight = None;
            }
            if result.is_ok() {
                self.rival_fetched_this_session.insert((&result_target).into());
            }
            if self.active_rival.as_ref() != Some(&result_target) {
                if self
                    .active_rival
                    .as_ref()
                    .is_some_and(|a| a.same_rival_other_rule(&result_target))
                    && let Ok(scores) = result
                {
                    self.active_rival_scores.insert(result_target.rule_mode, scores);
                    continue;
                }
                tracing::debug!(rival = %result_target.rival_id, "discarding stale rival score fetch");
                continue;
            }
            match result {
                Ok(scores) => {
                    self.rival_pending = None;
                    self.rival_disk_state = RivalDiskState::Idle;
                    let count = scores.len();
                    self.active_rival_scores.insert(result_target.rule_mode, scores);
                    tracing::info!(
                        rival = %result_target.rival_id,
                        scores = count,
                        elapsed_ms = requested_at.elapsed().as_millis(),
                        "rival score cache updated"
                    );
                }
                Err(error) => tracing::warn!(
                    rival = %result_target.rival_id,
                    %error,
                    "failed to refresh rival score cache; keeping local cache"
                ),
            }
        }

        self.poll_rival_disk(target.as_ref(), profile_root);
        let Some(target) = target else {
            self.rival_pending = None;
            return;
        };
        if self.rival_in_flight.is_some() {
            return;
        }
        let Some(since) = self.rival_pending else {
            return;
        };
        if since.elapsed() < FETCH_DEBOUNCE {
            return;
        }
        self.rival_pending = None;
        let requested_at = Instant::now();
        self.rival_in_flight = Some((target.clone(), requested_at));
        spawn_rival_fetch(target, profile_root, requested_at, self.rival_sender.clone());
    }

    fn poll_rival_disk(&mut self, target: Option<&SelectRivalFetchTarget>, profile_root: &Path) {
        if let Some(rx) = &self.rival_disk_result {
            let result = match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                result => result,
            };
            self.rival_disk_result = None;
            if self.rival_disk_state == RivalDiskState::Loading {
                self.rival_disk_state = RivalDiskState::Idle;
                match result {
                    Ok(Ok(scores)) => {
                        if let Some(target) = target {
                            self.active_rival_scores.insert(target.rule_mode, scores);
                        }
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(%error, "rival score disk cache is unavailable")
                    }
                    Err(error) => tracing::warn!(%error, "rival cache worker disconnected"),
                }
            }
        }
        if self.rival_disk_state == RivalDiskState::Pending
            && let Some(target) = target
        {
            let target = target.clone();
            let path = profile_root.join("network.db");
            let (tx, rx) = channel();
            self.rival_disk_state = RivalDiskState::Loading;
            self.rival_disk_result = Some(rx);
            std::thread::spawn(move || {
                let result = crate::storage::network_db::NetworkDatabase::open(&path)
                    .and_then(|db| {
                        db.rival_scores(&target.provider, &target.rival_id, &target.body)
                    })
                    .map(|scores| index_rival_scores(&target.provider, scores));
                let _ = tx.send(result);
            });
        }
    }

    /// 毎フレーム呼ぶ。取得完了の取り込みと、カーソル譜面の取得予約を行う。
    /// `context` は rule mode / 解決済み LN policy / DOUBLE など
    /// ランキング条件を表す文字列。BMS-IR は譜面ごとに取得条件を照合する。
    pub fn update(
        &mut self,
        ir_config: &IrConfig,
        profile_root: &Path,
        context: &str,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
        selected: Option<[u8; 32]>,
        selected_md5: Option<[u8; 16]>,
        total_notes: Option<u32>,
    ) {
        self.update_context(ir_config, context);
        self.last_course = None;

        let Some(provider) = enabled_provider(ir_config) else {
            return;
        };
        let Some(sha256) = selected else {
            self.pending = None;
            self.last_chart = None;
            return;
        };
        let key = self.chart_key(
            sha256,
            BmsIrChartFilter {
                md5: selected_md5,
                total_notes,
                ln_policy,
                double_option,
                rule_mode,
            },
        );
        let reselected = self.last_chart.replace(key) != Some(key);
        if self.cache.get(&sha256).is_some_and(|entry| {
            entry.bms_ir_filter != key.bms_ir_filter
                || (reselected
                    && entry.retry_after.is_some_and(|delay| entry.completed_at.elapsed() >= delay))
        }) {
            self.cache.remove(&sha256);
        }
        if self
            .in_flight
            .as_ref()
            .is_some_and(|(_, active, _)| active.sha256 == sha256 && *active != key)
        {
            self.in_flight = None;
        }
        if self.cache.get(&sha256).is_some_and(|entry| entry.battle_entries_loaded)
            || self.in_flight.as_ref().is_some_and(|(_, active, _)| *active == key)
        {
            self.pending = None;
            return;
        }
        match self.pending {
            Some((pending_key, since)) if pending_key == key => {
                if since.elapsed() >= FETCH_DEBOUNCE && self.in_flight.is_none() {
                    self.pending = None;
                    self.start_chart_fetch(
                        provider,
                        profile_root,
                        ln_policy,
                        double_option,
                        rule_mode,
                        sha256,
                        selected_md5,
                        total_notes,
                    );
                }
            }
            _ => self.pending = Some((key, Instant::now())),
        }
    }

    /// オートプレイ・リプレイ再生のリザルト用に、選曲キャッシュのランキングを引く。
    ///
    /// beatoraja と同じく、選曲で取得したランキングを使い回す。キャッシュに無く
    /// 取得中でもなければ、選曲のカーソル待ちを経ずに1回だけ取得を始める。
    /// 結果は選曲キャッシュに入るため、選曲へ戻っても取り直さない。
    /// `context` が選曲キャッシュの条件と異なる場合は、キャッシュを捨てずに
    /// [`SelectIrResultLookup::Unavailable`] を返す。
    #[allow(clippy::too_many_arguments)]
    pub fn result_chart_ranking(
        &mut self,
        ir_config: &IrConfig,
        profile_root: &Path,
        context: &str,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
        sha256: [u8; 32],
        md5: Option<[u8; 16]>,
        total_notes: Option<u32>,
    ) -> SelectIrResultLookup {
        if self.context != context || self.bms_ir_session != ranking_session(ir_config) {
            return SelectIrResultLookup::Unavailable;
        }
        self.drain_chart_fetches();
        let Some(provider) = enabled_provider(ir_config) else {
            return SelectIrResultLookup::Unavailable;
        };
        let key = self.chart_key(
            sha256,
            BmsIrChartFilter { md5, total_notes, ln_policy, double_option, rule_mode },
        );
        if let Some(entry) = self.cache.get(&sha256) {
            if entry.bms_ir_filter != key.bms_ir_filter {
                return SelectIrResultLookup::Unavailable;
            }
            return match &entry.global_ranking {
                Some(global) => SelectIrResultLookup::Loaded(Box::new(SelectIrResultRankings {
                    global: global.clone(),
                    self_and_rivals: entry.self_and_rivals_ranking.clone(),
                })),
                None => SelectIrResultLookup::Failed,
            };
        }
        if self.pending.is_some_and(|(pending, _)| pending.sha256 == sha256 && pending != key) {
            return SelectIrResultLookup::Unavailable;
        }
        if let Some((_, active, _)) = &self.in_flight
            && active.sha256 == sha256
        {
            return if *active == key {
                SelectIrResultLookup::Loading
            } else {
                SelectIrResultLookup::Unavailable
            };
        }
        // 別譜面の取得中は、終わってから始める (取得枠は1つ)。
        if self.in_flight.is_none() {
            if self.pending.is_some_and(|(pending, _)| pending.sha256 == sha256) {
                self.pending = None;
            }
            self.start_chart_fetch(
                provider,
                profile_root,
                ln_policy,
                double_option,
                rule_mode,
                sha256,
                md5,
                total_notes,
            );
        }
        SelectIrResultLookup::Loading
    }

    fn start_chart_fetch(
        &mut self,
        provider: (String, String),
        profile_root: &Path,
        ln_policy: LnScorePolicy,
        double_option: DoubleOptionScoreBucket,
        rule_mode: RuleMode,
        sha256: [u8; 32],
        md5: Option<[u8; 16]>,
        total_notes: Option<u32>,
    ) {
        let requested_at = Instant::now();
        let key = self.chart_key(
            sha256,
            BmsIrChartFilter { md5, total_notes, ln_policy, double_option, rule_mode },
        );
        self.in_flight = Some((self.context.clone(), key, requested_at));
        spawn_fetch(
            ResultIrQuery {
                bms_ir_session: self.bms_ir_session.clone(),
                local_score_id: None,
                profile_root: profile_root.to_path_buf(),
                provider: provider.0,
                base_url: provider.1,
                chart_sha256_hex: hash_to_hex(&sha256),
                chart_md5_hex: md5.as_ref().map(|md5| hash_to_hex(md5)),
                total_notes,
                ln_policy,
                double_option,
                rule_mode,
            },
            self.context.clone(),
            sha256,
            requested_at,
            self.sender.clone(),
        );
    }

    /// 完了した譜面ランキングの取得結果をキャッシュへ取り込む。
    fn drain_chart_fetches(&mut self) {
        while let Ok((result_context, sha256, requested_at, result)) = self.receiver.try_recv() {
            let Some((_, key, _)) =
                self.in_flight.take_if(|(context, key, in_flight_requested_at)| {
                    context == &result_context
                        && key.sha256 == sha256
                        && *in_flight_requested_at == requested_at
                })
            else {
                tracing::debug!(
                    old_context = %result_context,
                    current_context = %self.context,
                    "discarding stale select IR ranking fetch"
                );
                continue;
            };
            if (self.bms_ir_session.is_none() && result_context != self.context)
                || self.cache.get(&sha256).is_some_and(|entry| entry.completed_at >= requested_at)
            {
                tracing::debug!("discarding stale select IR ranking fetch");
                continue;
            }
            let completed_at = Instant::now();
            let session = self.bms_ir_session.as_ref();
            let entry = match result {
                Ok((global, self_and_rivals, rivals)) => {
                    let mut retry_after = None;
                    let mut matching_scope = |scope: Option<ScopeResult>| match scope? {
                        Ok(ranking)
                            if session.is_none() || ranking.all_rules == global.all_rules =>
                        {
                            Some(ranking)
                        }
                        Ok(_) => None,
                        Err(error) => {
                            retry_after = retry_after.max(self.retry_delay(&error));
                            None
                        }
                    };
                    let self_and_rivals = matching_scope(self_and_rivals);
                    let rivals = matching_scope(rivals);
                    let global_ranking = chart_ranking_to_result_ir_ranking(&global);
                    let self_and_rivals_ranking =
                        self_and_rivals.as_ref().map(chart_ranking_to_result_ir_ranking);
                    CachedChartIr {
                        bms_ir_filter: key.bms_ir_filter,
                        retry_after,
                        global: ranking_to_ir_snapshot(&global),
                        global_ranking: Some(global_ranking),
                        global_scroll_offset: 0,
                        self_and_rivals: self_and_rivals.as_ref().map(ranking_to_ir_snapshot),
                        self_and_rivals_ranking,
                        self_and_rivals_scroll_offset: 0,
                        rival: rivals.as_ref().and_then(top_rival_snapshot),
                        global_battle_entries: battle_entries(&global, session),
                        self_and_rivals_battle_entries: self_and_rivals
                            .as_ref()
                            .map(|ranking| battle_entries(ranking, session))
                            .unwrap_or_default(),
                        battle_entries_loaded: true,
                        global_targets: ranking_targets(&global),
                        rival_targets: rivals.as_ref().map(ranking_targets).unwrap_or_default(),
                        completed_at,
                    }
                }
                Err(error) => {
                    let state = if error.is::<crate::ir::folder_privacy::FolderIrDisabled>()
                        || error.is::<crate::ir::ranking::LocalOnlyRule>()
                    {
                        SkinIrState::Offline
                    } else {
                        tracing::debug!(%error, "select IR ranking fetch failed");
                        SkinIrState::Failed
                    };
                    CachedChartIr {
                        bms_ir_filter: key.bms_ir_filter,
                        retry_after: self.retry_delay(&error),
                        global: ResultIrSnapshot { state, ..Default::default() },
                        global_ranking: None,
                        global_scroll_offset: 0,
                        self_and_rivals: None,
                        self_and_rivals_ranking: None,
                        self_and_rivals_scroll_offset: 0,
                        rival: None,
                        global_battle_entries: Vec::new(),
                        self_and_rivals_battle_entries: Vec::new(),
                        battle_entries_loaded: true,
                        global_targets: Vec::new(),
                        rival_targets: Vec::new(),
                        completed_at,
                    }
                }
            };
            self.insert_entry(sha256, entry);
        }
    }

    fn drain_course_fetches(&mut self) {
        while let Ok((result_context, target, requested_at, result)) =
            self.course_receiver.try_recv()
        {
            let is_current =
                self.course_in_flight.as_ref().is_some_and(|(context, current, since)| {
                    context == &result_context && current == &target && *since == requested_at
                });
            if !is_current || (self.bms_ir_session.is_none() && result_context != self.context) {
                continue;
            }
            self.course_in_flight = None;
            if self
                .course_cache
                .get(&target)
                .is_some_and(|entry| entry.completed_at >= requested_at)
            {
                continue;
            }
            let completed_at = Instant::now();
            let retry_after = result.as_ref().err().and_then(|error| self.retry_delay(error));
            let (ir, ranking) = match result {
                Ok(ranking) => {
                    let ranking = course_ranking_to_result_ir_ranking(&ranking);
                    (result_ir_ranking_to_skin_snapshot(&ranking), Some(ranking))
                }
                Err(error)
                    if error.is::<crate::ir::folder_privacy::FolderIrDisabled>()
                        || error.is::<crate::ir::ranking::LocalOnlyRule>() =>
                {
                    (ResultIrSnapshot::default(), None)
                }
                Err(error) => {
                    tracing::debug!(%error, "select course IR ranking fetch failed");
                    (ResultIrSnapshot { state: SkinIrState::Failed, ..Default::default() }, None)
                }
            };
            if self.course_cache.len() >= CACHE_CAPACITY && !self.course_cache.contains_key(&target)
            {
                self.course_cache.clear();
            }
            self.course_cache.insert(
                target,
                CachedCourseIr { ir, ranking, scroll_offset: 0, completed_at, retry_after },
            );
        }
    }

    /// コース行用のグローバルIRランキングをデバウンス付きで取得する。
    pub fn update_course(
        &mut self,
        ir_config: &IrConfig,
        profile_root: &Path,
        context: &str,
        selected: Option<SelectCourseIrTarget>,
    ) {
        self.update_context(ir_config, context);
        self.last_chart = None;
        let Some(provider) = enabled_provider(ir_config) else {
            return;
        };
        let Some(target) = selected else {
            self.course_pending = None;
            self.last_course = None;
            return;
        };
        if self.last_course.as_ref() != Some(&target) {
            self.last_course = Some(target.clone());
            if self.course_cache.get(&target).is_some_and(|entry| {
                entry.retry_after.is_some_and(|delay| entry.completed_at.elapsed() >= delay)
            }) {
                self.course_cache.remove(&target);
            }
        }
        if self.course_cache.contains_key(&target)
            || self.course_in_flight.as_ref().is_some_and(|(_, current, _)| current == &target)
        {
            self.course_pending = None;
            return;
        }
        match &self.course_pending {
            Some((pending, since)) if pending == &target => {
                if since.elapsed() >= FETCH_DEBOUNCE && self.course_in_flight.is_none() {
                    self.course_pending = None;
                    let requested_at = Instant::now();
                    self.course_in_flight =
                        Some((self.context.clone(), target.clone(), requested_at));
                    spawn_course_fetch(
                        provider.0,
                        provider.1,
                        self.bms_ir_session.clone(),
                        profile_root.to_path_buf(),
                        self.context.clone(),
                        target,
                        requested_at,
                        self.course_sender.clone(),
                    );
                }
            }
            _ => self.course_pending = Some((target, Instant::now())),
        }
    }

    pub(crate) fn cache_loaded_result(
        &mut self,
        config: &IrConfig,
        loaded: crate::screens::result_ir::ResultIrLoadedChartRanking,
    ) {
        if loaded.ranking.scope != IrRankingScope::Global
            || loaded.bms_ir_session != self.bms_ir_session
            || loaded.bms_ir_session != ranking_session(config)
        {
            return;
        }
        let Ok(sha256) = hex_to_hash::<32>(&loaded.chart_sha256_hex) else {
            return;
        };
        let key = ChartFetchKey { sha256, bms_ir_filter: loaded.bms_ir_filter };
        if let Some(session) = &self.bms_ir_session {
            let selected_filter = self
                .cache
                .get(&sha256)
                .and_then(|entry| entry.bms_ir_filter)
                .or_else(|| {
                    self.in_flight
                        .as_ref()
                        .filter(|(_, active, _)| active.sha256 == sha256)
                        .and_then(|(_, active, _)| active.bms_ir_filter)
                })
                .or_else(|| {
                    self.pending
                        .filter(|(pending, _)| pending.sha256 == sha256)
                        .and_then(|(pending, _)| pending.bms_ir_filter)
                });
            let Some((selected, played)) = selected_filter.zip(key.bms_ir_filter) else {
                return;
            };
            if session.all_rules() != Some(loaded.ranking.all_rules.is_some()) {
                return;
            }
            if selected != played {
                // The score can also change a less specific Select ranking.
                // Refresh it with its own filter, never the Result's ranks.
                if selected.rule_mode == played.rule_mode
                    && selected.ln_policy == played.ln_policy
                    && selected.double_option == played.double_option
                {
                    self.cache.remove(&sha256);
                    self.in_flight.take_if(|(_, active, _)| active.sha256 == sha256);
                    self.pending =
                        Some((self.chart_key(sha256, selected), Instant::now() - FETCH_DEBOUNCE));
                }
                return;
            }
        }
        self.cache_result_for(key, &loaded.ranking);
    }

    #[cfg(test)]
    pub fn cache_result_global_ranking(
        &mut self,
        chart_sha256_hex: &str,
        ranking: &ResultIrRanking,
    ) {
        if let Ok(sha256) = hex_to_hash::<32>(chart_sha256_hex) {
            self.cache_result_for(ChartFetchKey { sha256, bms_ir_filter: None }, ranking);
        }
    }

    /// Result 画面で取得した Global ranking を選曲キャッシュへ反映する。
    fn cache_result_for(&mut self, key: ChartFetchKey, ranking: &ResultIrRanking) {
        let sha256 = key.sha256;
        let (
            self_and_rivals,
            self_and_rivals_ranking,
            self_and_rivals_scroll_offset,
            rival,
            rival_targets,
            global_scroll_offset,
        ) = self
            .cache
            .get(&sha256)
            .filter(|entry| {
                key.bms_ir_filter.is_none()
                    || entry
                        .global_ranking
                        .as_ref()
                        .is_some_and(|previous| previous.all_rules == ranking.all_rules)
            })
            .map(|entry| {
                (
                    entry.self_and_rivals.clone(),
                    entry.self_and_rivals_ranking.clone(),
                    entry.self_and_rivals_scroll_offset,
                    entry.rival.clone(),
                    entry.rival_targets.clone(),
                    entry.global_scroll_offset,
                )
            })
            .unwrap_or_default();
        self.insert_entry(
            sha256,
            CachedChartIr {
                bms_ir_filter: key.bms_ir_filter,
                retry_after: None,
                global: result_ir_ranking_to_skin_snapshot(ranking),
                global_ranking: Some(ranking.clone()),
                global_scroll_offset,
                self_and_rivals,
                self_and_rivals_ranking,
                self_and_rivals_scroll_offset,
                rival,
                // Result の表示用 ranking は G-BATTLE に必要な score identity を
                // 持たない。古い候補を残さず、Select 復帰時に完全な ranking を
                // 取得し直す。
                global_battle_entries: Vec::new(),
                self_and_rivals_battle_entries: Vec::new(),
                battle_entries_loaded: false,
                global_targets: result_ranking_targets(ranking),
                rival_targets,
                completed_at: Instant::now(),
            },
        );
        // プレイした譜面は既に選曲カーソルが安定しているため、通常のカーソル移動用
        // debounce を待たず、Select に戻った最初の update で再取得する。
        self.pending = Some((key, Instant::now() - FETCH_DEBOUNCE));
    }
}
