use super::{Renderer, ScreenshotCapture, surface::RendererErrorScopes};
use anyhow::{Context, Result, ensure};
use std::sync::mpsc;

/// Reusable staging buffer that captures a frame without waiting for it.
pub struct OffscreenReadback {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: wgpu::Texture,
    capture: ScreenshotCapture,
    pending: Option<PendingReadback>,
}

struct PendingReadback {
    submission: wgpu::SubmissionIndex,
    ready: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl OffscreenReadback {
    pub fn enqueue(&mut self) -> Result<()> {
        ensure!(self.pending.is_none(), "offscreen readback still pending");
        let mut commands = self.device.create_command_encoder(&Default::default());
        self.capture.copy_from_texture(&mut commands, &self.target);
        let submission = self.queue.submit([commands.finish()]);
        let ready = self.capture.start_readback();
        self.pending = Some(PendingReadback { submission, ready });
        Ok(())
    }

    pub fn read(&mut self) -> Result<Vec<u8>> {
        let pending = self.pending.take().context("no offscreen readback pending")?;
        self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(pending.submission),
            timeout: None,
        })?;
        pending.ready.recv().context("frame readback disconnected")??;
        Ok(self.capture.mapped_rgba())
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
            capture,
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
