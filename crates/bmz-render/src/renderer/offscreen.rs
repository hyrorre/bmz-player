use super::{Renderer, ScreenshotCapture, surface::RendererErrorScopes};
use anyhow::{Context, Result, ensure};
use std::sync::mpsc;

/// Bytes produced by an [`OffscreenReadback`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadbackLayout {
    /// Packed 8-bit RGBA rows.
    Rgba,
    /// A full-resolution luma plane followed by interleaved half-resolution chroma.
    Nv12,
}

/// Reusable staging buffer that captures a frame without waiting for it.
pub struct OffscreenReadback {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: wgpu::Texture,
    capture: ReadbackCapture,
    pending: Option<PendingReadback>,
}

enum ReadbackCapture {
    Rgba(ScreenshotCapture),
    Nv12(Nv12Capture),
}

/// GPU conversion to NV12, so the encoder receives 1.5 bytes per pixel and
/// does not convert colors on the CPU.
struct Nv12Capture {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    planes: wgpu::Buffer,
    staging: wgpu::Buffer,
    groups: (u32, u32),
}

struct PendingReadback {
    submission: wgpu::SubmissionIndex,
    ready: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl OffscreenReadback {
    pub fn layout(&self) -> ReadbackLayout {
        match self.capture {
            ReadbackCapture::Rgba(_) => ReadbackLayout::Rgba,
            ReadbackCapture::Nv12(_) => ReadbackLayout::Nv12,
        }
    }

    pub fn enqueue(&mut self) -> Result<()> {
        ensure!(self.pending.is_none(), "offscreen readback still pending");
        let mut commands = self.device.create_command_encoder(&Default::default());
        let (submission, ready) = match &self.capture {
            ReadbackCapture::Rgba(capture) => {
                capture.copy_from_texture(&mut commands, &self.target);
                let submission = self.queue.submit([commands.finish()]);
                (submission, capture.start_readback())
            }
            ReadbackCapture::Nv12(capture) => {
                {
                    let mut pass = commands.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&capture.pipeline);
                    pass.set_bind_group(0, &capture.bind_group, &[]);
                    pass.dispatch_workgroups(capture.groups.0, capture.groups.1, 1);
                }
                commands.copy_buffer_to_buffer(
                    &capture.planes,
                    0,
                    &capture.staging,
                    0,
                    capture.planes.size(),
                );
                let submission = self.queue.submit([commands.finish()]);
                let (sender, ready) = mpsc::channel();
                capture.staging.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
                (submission, ready)
            }
        };
        self.pending = Some(PendingReadback { submission, ready });
        Ok(())
    }

    /// Whether a frame was enqueued and not read yet.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn read(&mut self) -> Result<Vec<u8>> {
        let mut rgba = Vec::new();
        self.read_into(&mut rgba)?;
        Ok(rgba)
    }

    /// Waits for the enqueued frame and replaces `frame` with its bytes in [`Self::layout`].
    pub fn read_into(&mut self, frame: &mut Vec<u8>) -> Result<()> {
        let pending = self.pending.take().context("no offscreen readback pending")?;
        self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(pending.submission),
            timeout: None,
        })?;
        pending.ready.recv().context("frame readback disconnected")??;
        match &self.capture {
            ReadbackCapture::Rgba(capture) => capture.mapped_rgba_into(frame),
            ReadbackCapture::Nv12(capture) => {
                let mapped = capture.staging.slice(..).get_mapped_range();
                frame.clear();
                frame.extend_from_slice(&mapped);
                drop(mapped);
                capture.staging.unmap();
            }
        }
        Ok(())
    }
}

impl Renderer {
    pub fn offscreen_readback(&self) -> Result<OffscreenReadback> {
        let gpu = self.gpu.as_ref().context("GPU is not attached")?;
        let target = gpu.export_target.as_ref().context("not an offscreen renderer")?;
        let scopes = RendererErrorScopes::push(&gpu.device);
        let capture = ScreenshotCapture::new(
            &gpu.device,
            gpu.config.width,
            gpu.config.height,
            gpu.config.format,
        );
        if let Some(error) = scopes.pop() {
            anyhow::bail!("cannot allocate offscreen readback buffer: {error}");
        }
        Ok(OffscreenReadback {
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
            target: target.clone(),
            capture: ReadbackCapture::Rgba(capture),
            pending: None,
        })
    }

    /// Whether [`Self::offscreen_readback_nv12`] supports this target. NV12 needs even
    /// dimensions, and the shader writes four luma samples per word.
    pub fn supports_nv12_readback(&self) -> bool {
        self.gpu.as_ref().is_some_and(|gpu| {
            gpu.export_target.as_ref().is_some_and(|target| {
                target.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
                    && target.width() % 4 == 0
                    && target.height() % 2 == 0
            })
        })
    }

    /// Like [`Self::offscreen_readback`], but converts each frame to NV12 on the GPU.
    pub fn offscreen_readback_nv12(&self) -> Result<OffscreenReadback> {
        ensure!(
            self.supports_nv12_readback(),
            "NV12 readback needs a sampled target with a width divisible by 4 and an even height"
        );
        let gpu = self.gpu.as_ref().context("GPU is not attached")?;
        let target = gpu.export_target.as_ref().context("not an offscreen renderer")?;
        let device = &gpu.device;
        let scopes = RendererErrorScopes::push(device);
        let (width, height) = (target.width(), target.height());
        let size = u64::from(width) * u64::from(height) * 3 / 2;
        let planes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bmz offline NV12 planes"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bmz offline NV12 readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bmz offline NV12 conversion"),
            source: wgpu::ShaderSource::Wgsl(include_str!("nv12.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("bmz offline NV12 conversion"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let view = target.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bmz offline NV12 conversion"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry { binding: 1, resource: planes.as_entire_binding() },
            ],
        });
        if let Some(error) = scopes.pop() {
            anyhow::bail!("cannot allocate NV12 readback resources: {error}");
        }
        Ok(OffscreenReadback {
            device: device.clone(),
            queue: gpu.queue.clone(),
            target: target.clone(),
            capture: ReadbackCapture::Nv12(Nv12Capture {
                pipeline,
                bind_group,
                planes,
                staging,
                groups: ((width / 4).div_ceil(16), (height / 2).div_ceil(8)),
            }),
            pending: None,
        })
    }

    /// Wait for the complete rendered frame.
    pub fn read_offscreen_rgba(&self) -> Result<Vec<u8>> {
        let mut readback = self.offscreen_readback()?;
        readback.enqueue()?;
        readback.read()
    }
}

#[cfg(windows)]
pub use dx12::Dx12Offscreen;

#[cfg(windows)]
mod dx12 {
    use super::*;
    use wgpu::hal::api::Dx12;
    use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device, ID3D12Resource};

    /// Keeps the native offscreen resources alive for the video encoder.
    pub struct Dx12Offscreen {
        pub device: ID3D12Device,
        pub queue: ID3D12CommandQueue,
        pub texture: ID3D12Resource,
        wgpu_device: wgpu::Device,
        wgpu_queue: wgpu::Queue,
        wgpu_texture: wgpu::Texture,
    }

    impl Dx12Offscreen {
        /// Schedule the barrier before the native encoder submits a copy on the same queue.
        pub fn transition_to_copy_source(&self) {
            let mut commands = self.wgpu_device.create_command_encoder(&Default::default());
            commands.transition_resources(
                std::iter::empty(),
                std::iter::once(wgpu::TextureTransition {
                    texture: &self.wgpu_texture,
                    selector: None,
                    state: wgpu::TextureUses::COPY_SRC,
                }),
            );
            self.wgpu_queue.submit([commands.finish()]);
        }
    }

    impl Renderer {
        pub fn nvidia_dx12_offscreen(&self) -> Option<Dx12Offscreen> {
            let gpu = self.gpu.as_ref()?;
            if gpu.adapter_info.vendor != 0x10de {
                return None;
            }
            let target = gpu.export_target.as_ref()?;
            // Clone the native interfaces while their guards are held. The wgpu handles
            // keep resource tracking alive for all subsequent copy-source transitions.
            unsafe {
                let device = gpu.device.as_hal::<Dx12>()?;
                let texture = target.as_hal::<Dx12>()?;
                Some(Dx12Offscreen {
                    device: device.raw_device().clone(),
                    queue: device.raw_queue().clone(),
                    texture: texture.raw_resource().clone(),
                    wgpu_device: gpu.device.clone(),
                    wgpu_queue: gpu.queue.clone(),
                    wgpu_texture: target.clone(),
                })
            }
        }
    }
}
