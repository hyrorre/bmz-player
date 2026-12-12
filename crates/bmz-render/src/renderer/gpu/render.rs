use super::*;

impl WgpuRenderer {
    pub(in crate::renderer) fn render_plan(
        &mut self,
        plan: &DrawPlan,
        canvas_policy: CanvasRenderPolicy,
        internal_resolution_mode: InternalResolutionMode,
        font_sets: &SkinFontSets,
        egui: Option<&EguiFrame>,
        screenshot_request: Option<&ScreenshotRequest>,
        pre_present_notify: impl FnOnce(),
    ) -> Result<(RenderSurfaceStatus, GpuRenderTimings)> {
        if self.check_device_loss()? {
            // Terminal: there will be no resumed frame on this device. Do not
            // upload egui deltas to a device already known to be lost.
            return Ok((RenderSurfaceStatus::Recovering, GpuRenderTimings::default()));
        }
        // TexturesDelta is an ordered stream, independent of presentation.
        // Apply sets before any early return, and frees after rendering OR skipping.
        if let Some(frame) = egui {
            self.egui.update_textures(&self.device, &self.queue, frame);
        }
        let result = self.render_plan_inner(
            plan,
            canvas_policy,
            internal_resolution_mode,
            font_sets,
            egui,
            screenshot_request,
            pre_present_notify,
        );
        if let Some(frame) = egui {
            self.egui.free_textures(frame);
        }
        result
    }

    fn render_plan_inner(
        &mut self,
        plan: &DrawPlan,
        canvas_policy: CanvasRenderPolicy,
        internal_resolution_mode: InternalResolutionMode,
        font_sets: &SkinFontSets,
        egui: Option<&EguiFrame>,
        screenshot_request: Option<&ScreenshotRequest>,
        pre_present_notify: impl FnOnce(),
    ) -> Result<(RenderSurfaceStatus, GpuRenderTimings)> {
        let draw_start = Instant::now();
        let mut timings = GpuRenderTimings::default();
        self.poll_screenshot_work();
        if let Some(status) = self.surface_blocked_status() {
            timings.draw_us = draw_start.elapsed().as_micros();
            return Ok((status, timings));
        }

        let surface_size = SurfaceSize { width: self.config.width, height: self.config.height };
        if !surface_size.is_drawable() {
            timings.draw_us = draw_start.elapsed().as_micros();
            return Ok((RenderSurfaceStatus::SkippedZeroSize, timings));
        }
        let output_viewport = CanvasViewport::from_policy(surface_size, canvas_policy);
        let internal_render_size =
            canvas_policy.internal_render_size(surface_size, internal_resolution_mode);
        let render_size = internal_render_size.unwrap_or(surface_size);
        let canvas_viewport = CanvasViewport::from_policy(render_size, canvas_policy);
        let overlay_start = plan
            .commands
            .iter()
            .rposition(|command| match command {
                DrawCommand::OverlayRect { .. } => false,
                DrawCommand::Text { style, .. } => {
                    !matches!(style.layer, TextLayer::Overlay | TextLayer::OverlayPanel)
                }
                _ => true,
            })
            .map_or(0, |index| index + 1);
        let (scene_commands, overlay_commands) = plan.commands.split_at(overlay_start);

        let text_start = Instant::now();
        // Use one atlas frame and instance buffer for both passes.
        let mut text_frame = self.build_text_frame(
            [(scene_commands, canvas_viewport.content_size()), (overlay_commands, surface_size)],
            font_sets,
        );
        let overlay_text_count = overlay_commands
            .iter()
            .filter(|command| matches!(command, DrawCommand::Text { .. }))
            .count();
        let scene_text_count = text_frame.command_quad_counts.len() - overlay_text_count;
        let overlay_bytes =
            text_frame.command_quad_counts[scene_text_count..].iter().sum::<usize>()
                * TEXT_INSTANCE_BYTES;
        let scene_text_end = text_frame.instances.len() - overlay_bytes;
        if !canvas_viewport.is_identity() {
            canvas_viewport.transform_text_instances(&mut text_frame.instances[..scene_text_end]);
            canvas_viewport.transform_text_caret_rects(
                &mut text_frame.command_caret_rects[..scene_text_count],
            );
        }
        timings.text_us = text_start.elapsed().as_micros();
        let geometry_start = Instant::now();
        self.prepare_ambient(plan, canvas_viewport.content_size());
        let mut geometry = std::mem::take(&mut self.geometry_scratch);
        encode_plan_geometry_into(
            scene_commands,
            &text_frame,
            render_size,
            canvas_viewport,
            &mut |rects, cache| self.offscreen_rect_batch_texture(rects, cache, render_size),
            &mut geometry,
        );
        let geometry_stats = geometry.stats();
        append_output_geometry(
            overlay_commands,
            &text_frame,
            scene_text_count,
            scene_text_end,
            surface_size,
            &mut geometry,
        );
        let overlay_steps = &geometry.output_steps;
        let has_overlay = !overlay_steps.is_empty();
        timings.steps = geometry_stats.steps + overlay_steps.len();
        timings.rect_steps = geometry_stats.rect_steps
            + overlay_steps.iter().filter(|step| matches!(step, DrawStep::Rects { .. })).count();
        timings.image_steps = geometry_stats.image_steps;
        timings.text_steps = geometry_stats.text_steps
            + overlay_steps.iter().filter(|step| matches!(step, DrawStep::Text { .. })).count();
        timings.rect_instances = geometry.rects.len() / RECT_INSTANCE_BYTES;
        timings.image_instances = geometry_stats.image_instances;
        timings.text_instances =
            geometry_stats.text_instances + overlay_bytes / TEXT_INSTANCE_BYTES;
        timings.geometry_us = geometry_start.elapsed().as_micros();
        let upload_start = Instant::now();
        self.ensure_rect_buffer(geometry.rects.len());
        if let Some(buffer) = &self.rect_buffer
            && !geometry.rects.is_empty()
        {
            self.queue.write_buffer(buffer, 0, &geometry.rects);
        }
        self.ensure_image_buffer(geometry.images.len());
        if let Some(buffer) = &self.image_buffer
            && !geometry.images.is_empty()
        {
            self.queue.write_buffer(buffer, 0, &geometry.images);
        }
        let text_instance_upload_start = Instant::now();
        self.upload_text_instances(&text_frame);
        timings.text_instance_upload_us = text_instance_upload_start.elapsed().as_micros();
        let text_atlas_upload_start = Instant::now();
        let text_upload = self.upload_text_atlas(&text_frame);
        timings.text_atlas_upload_us = text_atlas_upload_start.elapsed().as_micros();
        timings.text_atlas_writes = text_upload.writes;
        timings.text_atlas_upload_bytes = text_upload.bytes;
        timings.text_atlas_full_uploads = text_upload.full_uploads;
        timings.text_atlas_region_uploads = text_upload.region_uploads;
        timings.text_atlas_rebuilds = usize::from(text_frame.atlas_rebuilt);
        timings.upload_us = upload_start.elapsed().as_micros();

        let submit_start = Instant::now();
        let surface_start = Instant::now();
        if self.check_device_loss()? {
            return Ok((RenderSurfaceStatus::Recovering, timings));
        }
        #[cfg(test)]
        if let Some(test) = &mut self.surface_test {
            test.acquire_calls += 1;
        }
        let acquired = self.acquire_surface_texture();
        let output = if let Some(acquired) = acquired {
            Some(match acquired {
                // Suboptimal still owns a valid image. Present it normally; do
                // not configure while this image or its texture/view is alive.
                // Resized/Outdated reconfiguration runs only after this call
                // returns and all acquired-image references have been dropped.
                wgpu::CurrentSurfaceTexture::Success(output)
                | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
                status @ (wgpu::CurrentSurfaceTexture::Lost
                | wgpu::CurrentSurfaceTexture::Outdated) => {
                    self.invalidate_surface(
                        if matches!(status, wgpu::CurrentSurfaceTexture::Lost) {
                            SurfaceConfigureReason::Lost
                        } else {
                            SurfaceConfigureReason::Outdated
                        },
                    );
                    timings.surface_us = surface_start.elapsed().as_micros();
                    timings.submit_us = submit_start.elapsed().as_micros();
                    timings.draw_us = draw_start.elapsed().as_micros();
                    self.geometry_scratch = geometry;
                    return Ok((
                        self.surface_blocked_status().unwrap_or(RenderSurfaceStatus::Reconfigured),
                        timings,
                    ));
                }
                wgpu::CurrentSurfaceTexture::Timeout => {
                    timings.surface_us = surface_start.elapsed().as_micros();
                    timings.submit_us = submit_start.elapsed().as_micros();
                    timings.draw_us = draw_start.elapsed().as_micros();
                    self.geometry_scratch = geometry;
                    return Ok((RenderSurfaceStatus::TimedOut, timings));
                }
                wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => {
                    timings.surface_us = surface_start.elapsed().as_micros();
                    timings.submit_us = submit_start.elapsed().as_micros();
                    timings.draw_us = draw_start.elapsed().as_micros();
                    self.geometry_scratch = geometry;
                    return Ok((RenderSurfaceStatus::TimedOut, timings));
                }
            })
        } else {
            None
        };
        timings.surface_us = surface_start.elapsed().as_micros();
        let texture = output
            .as_ref()
            .map(|o| o.texture.clone())
            .or_else(|| self.export_target.clone())
            .expect("render target exists");
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let screenshot_target = if screenshot_request.is_some()
            && !self.config.usage.contains(wgpu::TextureUsages::COPY_SRC)
        {
            self.ensure_screenshot_target(surface_size);
            self.screenshot_target.as_ref()
        } else {
            None
        };
        // Clone the handles so later preparation can update the renderer's caches.
        let screenshot_target = screenshot_target
            .map(|target| (target.texture.clone(), target.view.clone(), target.bind_group.clone()));
        let composition_view = screenshot_target.as_ref().map_or(&view, |(_, view, _)| view);
        // image ステップごとの bind group を、レンダーパスが encoder を借りる前に作る。
        // steps 内の image ステップと同じ順序で並ぶ。
        let bind_start = Instant::now();
        let mut image_bind_groups = std::mem::take(&mut self.image_bind_group_scratch);
        image_bind_groups.clear();
        image_bind_groups.reserve(geometry_stats.image_steps);
        for step in &geometry.steps {
            if let DrawStep::Image { texture, sampling, .. } = step {
                image_bind_groups
                    .push(self.image_bind_group(*texture, *sampling == ImageSampling::Linear));
            }
        }
        let text_bind_group = self.text_bind_group();
        timings.bind_us = bind_start.elapsed().as_micros();
        let internal_target = internal_render_size.map(|size| {
            self.ensure_internal_scene_target(size);
            self.update_upscale_instance(output_viewport.rect, surface_size);
            let target =
                self.internal_scene_target.as_ref().expect("internal scene target was created");
            (target.view.clone(), target.bind_group.clone())
        });
        let encode_start = Instant::now();
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("bmz-render clear encoder"),
        });
        self.texture_uploads.encode(&mut encoder);
        self.encode_video_conversions(&mut encoder);
        self.encode_ambient(&mut encoder);
        let draw_resources = PlanGeometryDrawResources {
            rect_pipeline: &self.rect_pipeline,
            rect_buffer: self.rect_buffer.as_ref(),
            image_pipeline: &self.image_pipeline,
            image_beatoraja_bilinear_pipeline: &self.image_beatoraja_bilinear_pipeline,
            image_add_pipeline: &self.image_add_pipeline,
            image_multiply_pipeline: &self.image_multiply_pipeline,
            image_multiply_alpha_pipeline: &self.image_multiply_alpha_pipeline,
            image_invert_destination_pipeline: &self.image_invert_destination_pipeline,
            image_composite_pipelines: &self.image_composite_pipelines,
            image_subtract_pipeline: &self.image_subtract_pipeline,
            image_premultiplied_pipeline: &self.image_premultiplied_pipeline,
            image_layer_pipeline: &self.image_layer_pipeline,
            image_invert_pipeline: &self.image_invert_pipeline,
            image_bind_groups: &image_bind_groups,
            image_buffer: self.image_buffer.as_ref(),
            text_pipelines: &self.text_pipelines,
            text_bind_group: text_bind_group.as_ref(),
            text_buffer: self.text_buffer.as_ref(),
        };
        if let Some((internal_view, upscale_bind_group)) = &internal_target {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bmz-render internal scene pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: internal_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(plan.clear.to_wgpu()),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw_plan_geometry(&mut pass, &geometry.steps, draw_resources);
            }
            self.blit_scene(
                &mut encoder,
                composition_view,
                upscale_bind_group,
                &self.upscale_buffer,
                plan.clear.to_wgpu(),
            );
            if has_overlay {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bmz-render overlay pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: composition_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw_plan_geometry(&mut pass, overlay_steps, draw_resources);
            }
        } else {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("bmz-render scene surface pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: composition_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(plan.clear.to_wgpu()),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            draw_plan_geometry(&mut pass, &geometry.steps, draw_resources);
            if has_overlay {
                pass.set_scissor_rect(0, 0, surface_size.width, surface_size.height);
                draw_plan_geometry(&mut pass, overlay_steps, draw_resources);
            }
        }

        // ゲーム / スキン描画の上に egui を重ねる。staging 用 CommandBuffer は
        // egui パスを含む encoder より前に submit する必要がある。
        let egui_staging = match egui {
            Some(frame) => self.egui.paint(
                &self.device,
                &self.queue,
                &mut encoder,
                composition_view,
                frame,
                [self.config.width, self.config.height],
            ),
            None => Vec::new(),
        };

        if let Some((_, _, bind_group)) = &screenshot_target {
            self.blit_scene(
                &mut encoder,
                &view,
                bind_group,
                self.screenshot_blit_buffer.as_ref().expect("screenshot quad was created"),
                plan.clear.to_wgpu(),
            );
        }
        let screenshot = screenshot_request.map(|request| {
            let source = screenshot_target.as_ref().map_or(&texture, |(texture, _, _)| texture);
            let capture = ScreenshotCapture::new(
                &self.device,
                self.config.width,
                self.config.height,
                source.format(),
            );
            capture.copy_from_texture(&mut encoder, source);
            (request.clone(), capture)
        });
        let command_buffer = encoder.finish();
        timings.encode_us = encode_start.elapsed().as_micros();
        let queue_start = Instant::now();
        if self.check_device_loss()? {
            return Ok((RenderSurfaceStatus::Recovering, timings));
        }
        self.queue.submit(egui_staging.into_iter().chain(std::iter::once(command_buffer)));
        self.texture_uploads.submitted();
        timings.queue_us = queue_start.elapsed().as_micros();
        if let Some((request, capture)) = screenshot {
            self.enqueue_screenshot_readback(request, capture);
        }
        self.image_bind_group_scratch = image_bind_groups;
        self.geometry_scratch = geometry;
        let present_start = Instant::now();
        if self.check_device_loss()? {
            return Ok((RenderSurfaceStatus::Recovering, timings));
        }
        if let Some(output) = output {
            pre_present_notify();
            output.present();
        }
        timings.present_us = present_start.elapsed().as_micros();
        timings.submit_us = submit_start.elapsed().as_micros();
        timings.draw_us = draw_start.elapsed().as_micros();
        Ok((RenderSurfaceStatus::Rendered, timings))
    }

    fn blit_scene(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        bind_group: &wgpu::BindGroup,
        quad: &wgpu::Buffer,
        clear: wgpu::Color,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bmz-render scene blit"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.upscale_pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.set_vertex_buffer(0, quad.slice(..));
        pass.draw(0..6, 0..1);
    }

    fn acquire_surface_texture(&mut self) -> Option<wgpu::CurrentSurfaceTexture> {
        #[cfg(test)]
        if let Some(status) = self.surface_test.as_mut().and_then(|test| test.acquire_result.take())
        {
            return Some(status);
        }
        self.surface.as_ref().map(wgpu::Surface::get_current_texture)
    }
}
