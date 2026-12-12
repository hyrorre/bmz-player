//! A window that shows only egui, without the skin renderer. The Linux update progress window
//! uses it: a small process that must start quickly and draw nothing else.
use super::*;

pub struct EguiSurface {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    painter: EguiPainter,
}

impl EguiSurface {
    /// Tries the backends in the same order as the renderer's automatic choice.
    pub fn new<T, D>(window: T, display: D, size: SurfaceSize) -> Result<Self>
    where
        T: Into<wgpu::SurfaceTarget<'static>> + Clone,
        D: wgpu::wgt::WgpuHasDisplayHandle + Clone + 'static,
    {
        let enabled = wgpu::Instance::enabled_backend_features();
        let mut failures = Vec::new();
        for &backend in fallback_wgpu_backends(WgpuBackend::Auto) {
            if !enabled.intersects(backend.to_wgpu()) {
                continue;
            }
            match Self::with_backend(window.clone(), display.clone(), size, backend) {
                Ok(surface) => return Ok(surface),
                Err(error) => failures.push(format!("{backend:?}: {error:#}")),
            }
        }
        anyhow::bail!("could not initialize a window surface: {}", failures.join("; "))
    }

    fn with_backend<T, D>(
        window: T,
        display: D,
        size: SurfaceSize,
        backend: WgpuBackend,
    ) -> Result<Self>
    where
        T: Into<wgpu::SurfaceTarget<'static>>,
        D: wgpu::wgt::WgpuHasDisplayHandle + 'static,
    {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backend.to_wgpu();
        descriptor.display = Some(Box::new(display));
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance.create_surface(window).context("failed to create wgpu surface")?;
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .context("no compatible GPU adapter found")?;
        let adapter_limits = adapter.limits();
        // egui needs no more than a GLES 3.0 device offers.
        let required_limits = wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter_limits.clone())
            .using_alignment(adapter_limits);
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("bmz egui window device"),
            required_features: wgpu::Features::empty(),
            required_limits,
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .context("failed to request wgpu device")?;
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow!("surface is not supported by the selected adapter"))?;
        // egui writes gamma-encoded colors, like the rest of BMZ: see `WgpuRenderer::new`.
        config.format = config.format.remove_srgb_suffix();
        config.present_mode = wgpu::PresentMode::Fifo;
        surface.configure(&device, &config);
        let painter = EguiPainter::new(&device, config.format);
        Ok(Self { surface, device, queue, config, painter })
    }

    pub fn resize(&mut self, size: SurfaceSize) {
        if size.is_drawable()
            && (size.width, size.height) != (self.config.width, self.config.height)
        {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Clears the window with `background` and draws `frame` on it. Returns false when the
    /// window could not be drawn this time; the caller draws again on the next redraw.
    pub fn paint(&mut self, frame: &EguiFrame, background: egui::Color32) -> bool {
        // The texture changes must be applied even when nothing can be drawn.
        self.painter.update_textures(&self.device, &self.queue, frame);
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(output)
            | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                self.painter.free_textures(frame);
                return false;
            }
            _ => {
                self.painter.free_textures(frame);
                return false;
            }
        };
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("bmz egui window"),
        });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bmz egui window clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color(background)),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let size = [self.config.width, self.config.height];
        let staging =
            self.painter.paint(&self.device, &self.queue, &mut encoder, &view, frame, size);
        self.queue.submit(staging.into_iter().chain(Some(encoder.finish())));
        output.present();
        self.painter.free_textures(frame);
        true
    }
}

/// The surface is not sRGB, so the gamma-encoded color goes in as it is.
fn clear_color(color: egui::Color32) -> wgpu::Color {
    let [r, g, b, a] = color.to_normalized_gamma_f32();
    wgpu::Color { r: f64::from(r), g: f64::from(g), b: f64::from(b), a: f64::from(a) }
}
