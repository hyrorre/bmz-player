use super::*;

impl WinitApp {
    fn loading_another_profile_skin(&self, kind: SkinKind) -> bool {
        kind == SkinKind::Select
            && self.jobs.profile_change.as_ref().is_some_and(|change| change.switches_select_skin())
    }

    /// Recheck only while entering a scene. The visible VM's own live writes
    /// must not restart it or replace an unrelated background refresh.
    pub(super) fn entry_mixer_is_stale(&self, pending: &PendingUploadResult) -> bool {
        self.scene_skin_entry_waiting(pending.kind)
            && self.skin.skin_pipeline.is_pending(pending.kind)
            && pending.generation == self.skin.skin_pipeline.generation(pending.kind)
            && !self.loading_another_profile_skin(pending.kind)
            && self.skin_mixer_is_stale(
                pending.kind,
                pending.uploaded.as_ref().ok().map(|u| &u.load_dependencies),
            )
    }

    /// Runtime-only size readers update on the next frame. Rebuild only documents
    /// that read the old size during construction, or failed before attachment.
    pub(super) fn refresh_skin_screen_size(&mut self) {
        let size = self.renderer.render_target_size();
        if self.skin.skin_pipeline.screen_size == size {
            return;
        }
        self.skin.skin_pipeline.screen_size = size;
        for kind in [SkinKind::Select, SkinKind::Decide, SkinKind::Play, SkinKind::Result] {
            // Pending results expose their actual dependencies when they arrive.
            // Keep profile-change requests separate from the installed old profile.
            if self.skin.skin_pipeline.is_pending(kind) || self.loading_another_profile_skin(kind) {
                continue;
            }
            if self.skin.skin_pipeline.screen_load_needs_refresh(kind) {
                self.retry_skin_for_screen_size(kind);
            }
        }
    }

    pub(super) fn retry_skin_for_screen_size(&mut self, kind: SkinKind) -> Option<u64> {
        // During a profile switch the request already belongs to the next
        // profile, even when poll_profile_change has taken the pending job.
        self.retry_skin_for_output_change(kind, None)
    }

    pub(super) fn retry_skin_for_mixer(&mut self, kind: SkinKind) -> Option<u64> {
        self.retry_skin_for_output_change(kind, Some(self.current_skin_mixer()))
    }

    fn retry_skin_for_output_change(
        &mut self,
        kind: SkinKind,
        mixer: Option<(bmz_core::audio_mixer::MixerSettings, bool)>,
    ) -> Option<u64> {
        let pipeline = &mut self.skin.skin_pipeline;
        let mut request = pipeline.screen_request(kind)?;
        let old_generation = request.generation;
        let installed_dependencies = pipeline.screen_dependencies(kind);
        let was_pending = pipeline.is_pending(kind);
        let result_refresh = kind == SkinKind::Result
            && (!was_pending || pipeline.result_refresh_generation == Some(old_generation));
        request.generation = if kind == SkinKind::Result {
            pipeline.begin_result_load(result_refresh)
        } else {
            pipeline.bump_generation(kind)
        };
        request.runtime_state.screen_size = pipeline.screen_size;
        if let Some(mixer) = mixer {
            (request.runtime_state.mixer, request.runtime_state.mixer_supported) = mixer;
        }
        if let Some(dependencies) = installed_dependencies {
            request.runtime_state.pinned_random_file_paths = dependencies.random_file_paths;
        }
        if result_refresh {
            request.pinned_sources.clone_from(&pipeline.result_source_selections);
        }
        let generation = request.generation;
        spawn_skin_decode(pipeline, request.reuse_installed_fonts(pipeline));
        pipeline.set_pending(kind, true);
        let signature_state = match kind {
            SkinKind::Play => self.skin.last_play_skin_signature.as_mut().map(|s| &mut s.5),
            SkinKind::Result => self.skin.last_result_skin_signature.as_mut().map(|s| &mut s.4),
            _ => None,
        };
        if let Some(state) = signature_state {
            state.screen_size = pipeline.screen_size;
            if let Some(mixer) = mixer {
                (state.mixer, state.mixer_supported) = mixer;
            }
        }
        if kind == SkinKind::Select
            && let Some(change) = self.jobs.profile_change.as_mut()
        {
            change.replace_skin_generation(old_generation, generation);
        }
        // First Select needs this worker before its stale startup animation can finish.
        self.start_skin_upload_worker();
        self.frame.request_immediate_frame();
        self.request_redraw();
        Some(generation)
    }
}
