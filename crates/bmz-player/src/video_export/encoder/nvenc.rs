use super::DirectFailure;
use crate::cli::{VideoCodec, VideoExportOptions};
use anyhow::{Result, anyhow, bail};
use bmz_render::renderer::Dx12Offscreen;
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    ptr::NonNull,
};
use windows::core::Interface;

unsafe extern "C" {
    fn bmz_nvenc_open(
        device: *mut c_void,
        queue: *mut c_void,
        texture: *mut c_void,
        codec: u32,
        fps_num: u32,
        fps_den: u32,
        bitrate: u32,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    fn bmz_nvenc_submit(
        session: *mut c_void,
        texture: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn bmz_nvenc_read(
        session: *mut c_void,
        write: unsafe extern "C" fn(*mut c_void, *const u8, u32),
        context: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn bmz_nvenc_close(session: *mut c_void);
    fn bmz_nvenc_end(session: *mut c_void, error: *mut c_char, capacity: usize) -> i32;
}

pub(super) struct Dx12Nvenc {
    session: NonNull<c_void>,
    frame: Dx12Offscreen,
    output: BufWriter<File>,
    packet: Vec<u8>,
    pending: bool,
}

impl Dx12Nvenc {
    pub fn new(frame: Dx12Offscreen, options: &VideoExportOptions, output: &Path) -> Result<Self> {
        let output = BufWriter::new(File::create(output)?);
        let codec = match options.codec {
            VideoCodec::H264 => 0,
            VideoCodec::Hevc => 1,
            VideoCodec::Av1 => bail!("DX12 NVENC requires H.264 or H.265"),
        };
        let mut error = [0; 512];
        // The native encoder uses the same device and queue as wgpu. These
        // interfaces live in `frame` until after the encoder is destroyed.
        let session = unsafe {
            bmz_nvenc_open(
                frame.device.as_raw(),
                frame.queue.as_raw(),
                frame.texture.as_raw(),
                codec,
                options.fps.numerator,
                options.fps.denominator,
                options.bitrate_kbps.unwrap_or(0) * 1000,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let session = NonNull::new(session).ok_or_else(|| anyhow!(error_text(&error)))?;
        Ok(Self { session, frame, output, packet: Vec::new(), pending: false })
    }

    pub fn capture(&mut self) -> Result<()> {
        self.drain()?;
        self.frame.transition_to_copy_source();
        let mut error = [0; 512];
        // The copy is submitted on the same queue after the wgpu barrier.
        if unsafe {
            bmz_nvenc_submit(
                self.session.as_ptr(),
                self.frame.texture.as_raw(),
                error.as_mut_ptr(),
                error.len(),
            )
        } == 0
        {
            return Err(DirectFailure(error_text(&error)).into());
        }
        self.pending = true;
        Ok(())
    }

    fn drain(&mut self) -> Result<()> {
        if !self.pending {
            return Ok(());
        }
        let mut error = [0; 512];
        self.packet.clear();
        // The callback runs synchronously while the driver's packet is locked.
        let result = unsafe {
            bmz_nvenc_read(
                self.session.as_ptr(),
                copy_packet,
                (&mut self.packet as *mut Vec<u8>).cast(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        self.pending = false;
        if result == 0 {
            return Err(DirectFailure(error_text(&error)).into());
        }
        if self.packet.is_empty() {
            return Err(DirectFailure("NVENC produced an empty frame".into()).into());
        }
        self.output.write_all(&self.packet)?;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.drain()?;
        let mut error = [0; 512];
        // No mapped frame remains pending after `drain`.
        if unsafe { bmz_nvenc_end(self.session.as_ptr(), error.as_mut_ptr(), error.len()) } == 0 {
            return Err(DirectFailure(error_text(&error)).into());
        }
        self.output.flush()?;
        Ok(())
    }
}

impl Drop for Dx12Nvenc {
    fn drop(&mut self) {
        // Close before dropping `frame` so in-flight native copies keep their source alive.
        unsafe { bmz_nvenc_close(self.session.as_ptr()) };
    }
}

unsafe extern "C" fn copy_packet(context: *mut c_void, data: *const u8, size: u32) {
    // The bridge calls with the live Vec and a nonnull packet valid during this call.
    unsafe { &mut *context.cast::<Vec<u8>>() }
        .extend_from_slice(unsafe { std::slice::from_raw_parts(data, size as usize) });
}

fn error_text(error: &[c_char]) -> String {
    // The bridge uses snprintf, with space for a terminating null byte.
    unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy().into_owned()
}
