use super::*;

/// Native WASAPI's prefill is not evidence that the device consumes buffers.
fn required_callback_count(counted: u64, exclusive: bool) -> u64 {
    counted.saturating_add(1).max(if exclusive { 2 } else { 1 })
}

impl CpalOutput {
    pub fn play(&mut self, chart_zero_time: TimeUs) -> Result<(), CpalBackendError> {
        self.source.play(chart_zero_time);
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), ::cpal::Error> {
        self.source.pause();
        Ok(())
    }

    pub fn clock(&self) -> AudioClock {
        self.source.clock()
    }
}

impl CpalSharedOutput {
    /// Wait on the control thread, never on an audio callback, for a callback
    /// that starts after this call. The count alone would pass a stopped stream.
    pub fn wait_until_ready(&self, timeout: std::time::Duration) -> Result<(), &'static str> {
        let counted = self.inner.diagnostics.callback_count.load(Ordering::Acquire);
        let required = required_callback_count(counted, self.exclusive_buffer_frames().is_some());
        let deadline = Instant::now() + timeout;
        while self.inner.diagnostics.callback_count.load(Ordering::Acquire) < required {
            if Instant::now() >= deadline {
                return Err("audio callback startup timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(())
    }
    pub fn stream_info(&self) -> &CpalStreamInfo {
        &self.inner.info
    }
    pub fn play(&self) -> Result<(), CpalBackendError> {
        match &self.inner.stream {
            CpalOutputStream::Cpal(stream) => {
                stream.play().map_err(CpalBackendError::PlayStream)?;
            }
            #[cfg(all(target_os = "macos", feature = "experimental-coreaudio-ioproc"))]
            CpalOutputStream::CoreAudioIoProc(stream) => {
                stream
                    .play()
                    .map_err(|error| CpalBackendError::CoreAudioIoProc(error.to_string()))?;
            }
            #[cfg(windows)]
            CpalOutputStream::WasapiExclusive(stream) => {
                stream
                    .play()
                    .map_err(|error| CpalBackendError::WasapiExclusive(error.to_string()))?;
            }
        }
        Ok(())
    }

    pub fn uses_pulseaudio_host(&self) -> bool {
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd"
            ),
            feature = "pulseaudio"
        ))]
        {
            matches!(self.inner.host_id, ::cpal::HostId::PulseAudio)
        }
        #[cfg(not(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd"
            ),
            feature = "pulseaudio"
        )))]
        {
            let _ = self.inner.host_id;
            false
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.inner.sample_rate
    }

    /// IAudioClient3 の共有エンジン周期要求が現在のストリームで有効なら、
    /// 実効 engine period を CPAL client sample-rate の frames へ換算して返す。
    pub fn low_latency_shared_period_frames(&self) -> Option<u32> {
        #[cfg(windows)]
        {
            self.inner._low_latency_guard.as_ref().map(|guard| guard.info().client_period_frames)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// WASAPI 排他モードの実効 endpoint buffer frames。
    pub fn exclusive_buffer_frames(&self) -> Option<u32> {
        #[cfg(windows)]
        {
            match &self.inner.stream {
                CpalOutputStream::WasapiExclusive(stream) => Some(stream.info().buffer_frames),
                CpalOutputStream::Cpal(_) => None,
            }
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn take_diagnostics(&self) -> CpalOutputDiagnostics {
        self.inner.diagnostics.take_snapshot()
    }

    /// callbackから退避したsourceの破棄を専用workerへ通知する。
    /// window threadはmutex取得や大きなsample bankの破棄を行わない。
    pub fn reap_retired_sources(&self) {
        self.inner.source_reaper.wake();
    }

    /// Coalesce UI edits independently of the bounded audio source queue.
    pub fn set_mixer(&self, mut settings: bmz_core::audio_mixer::MixerSettings) {
        settings.normalize();
        // This Rc-owned handle is the only writer. Keep allocations and drops
        // outside the lock that the callback tries at the start of each buffer.
        let previous = match self.inner.output_commands.lock() {
            Ok(commands) => commands.mixer.settings,
            Err(_) => return,
        };
        let mut update = crate::effects::MixerUpdate::new(self.sample_rate(), previous, settings);
        if let Ok(mut commands) = self.inner.output_commands.lock() {
            commands.mixer.publish(&mut update);
        }
    }

    pub fn add_source(&self, engine: SharedAudioEngine) -> CpalOutputSource {
        self.add_source_with_kind(engine, CpalOutputSourceKind::Other)
    }

    pub fn add_source_with_kind(
        &self,
        engine: SharedAudioEngine,
        kind: CpalOutputSourceKind,
    ) -> CpalOutputSource {
        if let Ok(mut engine) = engine.lock() {
            // 実ストリームレートへ揃える。既に読込済みのサンプルもここで再変換され、
            // ミキサーは等倍(補間なし)で再生できる。
            engine.set_output_sample_rate(self.inner.sample_rate);
        }

        let id = self.inner.next_source_id.fetch_add(1, Ordering::Relaxed);
        push_output_command(
            &self.inner.output_commands,
            CpalOutputCommand::AddLegacySource { id, kind, engine: Arc::clone(&engine) },
        );

        let clock = AudioClock::with_position(
            self.inner.sample_rate,
            0,
            0,
            Arc::clone(&self.inner.current_frame),
            false,
        );
        CpalOutputSource { id, inner: Rc::downgrade(&self.inner), kind, engine, clock }
    }

    pub fn add_commanded_source_with_kind(
        &self,
        handle: AudioEngineHandle,
        kind: CpalOutputSourceKind,
    ) -> CpalCommandedOutputSource {
        if kind == CpalOutputSourceKind::System {
            handle.set_system_output_sample_rate(self.inner.sample_rate);
        } else {
            handle.set_output_sample_rate(self.inner.sample_rate);
        }
        let id = self.inner.next_source_id.fetch_add(1, Ordering::Relaxed);
        push_output_command(
            &self.inner.output_commands,
            CpalOutputCommand::AddCommandedSource { id, kind, engine: handle.processor() },
        );

        let clock = AudioClock::with_position(
            self.inner.sample_rate,
            0,
            0,
            Arc::clone(&self.inner.current_frame),
            false,
        );
        CpalCommandedOutputSource { id, inner: Rc::downgrade(&self.inner), kind, handle, clock }
    }
}

impl CpalOutputSource {
    pub fn kind(&self) -> CpalOutputSourceKind {
        self.kind
    }

    pub fn set_kind(&mut self, kind: CpalOutputSourceKind) {
        self.kind = kind;
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        push_output_command(
            &inner.output_commands,
            CpalOutputCommand::SetSourceKind { id: self.id, kind },
        );
    }

    pub fn play(&mut self, chart_zero_time: TimeUs) {
        self.clock.start(chart_zero_time);
    }

    pub fn pause(&mut self) {
        self.clock.pause();
    }

    pub fn clock(&self) -> AudioClock {
        self.clock.clone()
    }
}

impl Drop for CpalOutputSource {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        push_output_command(
            &inner.output_commands,
            CpalOutputCommand::RemoveSource { id: self.id },
        );
    }
}

impl CpalCommandedOutputSource {
    pub fn kind(&self) -> CpalOutputSourceKind {
        self.kind
    }

    pub fn handle(&self) -> AudioEngineHandle {
        self.handle.clone()
    }

    pub fn set_kind(&mut self, kind: CpalOutputSourceKind) {
        self.kind = kind;
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        push_output_command(
            &inner.output_commands,
            CpalOutputCommand::SetSourceKind { id: self.id, kind },
        );
    }

    pub fn play(&mut self, chart_zero_time: TimeUs) {
        self.clock.start(chart_zero_time);
    }

    pub fn set_playback_rate_percent(
        &mut self,
        rate: u16,
    ) -> Option<crate::clock::PlaybackRateChange> {
        self.clock.set_playback_rate_percent(rate)
    }

    pub fn play_at(&mut self, chart_zero_time: TimeUs, at: Instant) {
        self.clock.start_at(chart_zero_time, at);
    }

    pub fn pause(&mut self) {
        self.clock.pause();
    }

    pub fn pause_at(&mut self, chart_time: TimeUs) {
        self.clock.pause_at(chart_time);
    }

    pub fn clock(&self) -> AudioClock {
        self.clock.clone()
    }
}

impl Drop for CpalCommandedOutputSource {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        push_output_command(
            &inner.output_commands,
            CpalOutputCommand::RemoveSource { id: self.id },
        );
    }
}

#[cfg(test)]
mod ready_tests {
    use super::required_callback_count;

    #[test]
    fn readiness_needs_a_callback_after_the_wait_starts() {
        assert_eq!(required_callback_count(0, false), 1);
        assert_eq!(required_callback_count(500, false), 501);
    }

    #[test]
    fn exclusive_prefill_alone_is_not_ready() {
        assert_eq!(required_callback_count(0, true), 2);
        assert_eq!(required_callback_count(1, true), 2);
        assert_eq!(required_callback_count(500, true), 501);
    }
}
