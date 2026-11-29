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
        quality: u8,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    fn bmz_nvenc_slots() -> usize;
    fn bmz_nvenc_submit(
        session: *mut c_void,
        index: usize,
        texture: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn bmz_nvenc_read(
        session: *mut c_void,
        index: usize,
        write: unsafe extern "C" fn(*mut c_void, *const u8, u32),
        context: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn bmz_nvenc_close(session: *mut c_void, error: *mut c_char, capacity: usize) -> i32;
}

pub(super) struct Dx12Nvenc {
    session: Option<(NonNull<c_void>, Dx12Offscreen)>,
    output: BufWriter<File>,
    packet: Vec<u8>,
    slots: usize,
    next: usize,
    pending: usize,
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
                super::NVENC_DEFAULT_CQ,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let session = NonNull::new(session).ok_or_else(|| anyhow!(error_text(&error)))?;
        Ok(Self {
            session: Some((session, frame)),
            output,
            packet: Vec::new(),
            slots: unsafe { bmz_nvenc_slots() },
            next: 0,
            pending: 0,
        })
    }

    pub fn capture(&mut self) -> Result<()> {
        if self.pending == self.slots {
            self.drain()?;
        }
        let (session, frame) = self.session.as_ref().expect("encoder is open");
        frame.transition_to_copy_source();
        let mut error = [0; 512];
        // The copy is submitted on the same queue after the wgpu barrier.
        if unsafe {
            bmz_nvenc_submit(
                session.as_ptr(),
                self.next,
                frame.texture.as_raw(),
                error.as_mut_ptr(),
                error.len(),
            )
        } == 0
        {
            return Err(DirectFailure(error_text(&error)).into());
        }
        self.next = (self.next + 1) % self.slots;
        self.pending += 1;
        Ok(())
    }

    fn drain(&mut self) -> Result<()> {
        let oldest = (self.next + self.slots - self.pending) % self.slots;
        let mut error = [0; 512];
        self.packet.clear();
        let (session, _) = self.session.as_ref().expect("encoder is open");
        // The callback runs synchronously while the driver's packet is locked.
        let result = unsafe {
            bmz_nvenc_read(
                session.as_ptr(),
                oldest,
                copy_packet,
                (&mut self.packet as *mut Vec<u8>).cast(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if result == 0 {
            return Err(DirectFailure(error_text(&error)).into());
        }
        self.pending -= 1;
        if self.packet.is_empty() {
            return Err(DirectFailure("NVENC produced an empty frame".into()).into());
        }
        self.output.write_all(&self.packet)?;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        while self.pending != 0 {
            self.drain()?;
        }
        self.close()?;
        self.output.flush()?;
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        let Some((session, frame)) = self.session.take() else {
            return Ok(());
        };
        let mut error = [0; 512];
        // A failed close keeps the native session alive, so keep its wgpu source alive as well.
        if unsafe { bmz_nvenc_close(session.as_ptr(), error.as_mut_ptr(), error.len()) } == 0 {
            std::mem::forget(frame);
            return Err(DirectFailure(format!(
                "DX12 NVENC resources retained until export process exits: {}",
                error_text(&error)
            ))
            .into());
        }
        Ok(())
    }
}

impl Drop for Dx12Nvenc {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            crate::stdio::stderr_line(format_args!("{error:#}"));
        }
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
