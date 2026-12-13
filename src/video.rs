//! MP4 (H.264) writing through the Media Foundation sink writer, plus a small frame reader
//! used by the `--mp4-frame` debug command to check what was written.

use std::time::Duration;

use windows::Win32::Media::MediaFoundation::*;
use windows::core::*;

use crate::image::Image;
use crate::win::{err, wide};

const MF_VERSION: u32 = (MF_SDK_VERSION << 16) | MF_API_VERSION;

fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

/// Writes bottom-up BGRA frames (DIB order, as produced by a positive-height DIB section)
/// into an H.264 MP4 file. Hardware encoders are used when the system offers one.
pub struct Mp4Writer {
    writer: IMFSinkWriter,
    stream: u32,
    frame_bytes: usize,
    frame_duration: i64,
}

impl Mp4Writer {
    pub fn create(path: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        if width < 2 || height < 2 || width % 2 == 1 || height % 2 == 1 {
            return Err(err("video size must be even"));
        }
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let attrs = {
                let mut a = None;
                MFCreateAttributes(&mut a, 2)?;
                a.ok_or_else(|| err("MFCreateAttributes"))?
            };
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let p = wide(path);
            let writer = MFCreateSinkWriterFromURL(PCWSTR(p.as_ptr()), None, &attrs)?;

            // Roughly 0.1 bit per pixel per frame: ~6 Mbps for 1080p30, clamped to a sane range.
            let bitrate = ((width as u64 * height as u64 * fps as u64) / 10).clamp(1_000_000, 24_000_000) as u32;
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            let stream = writer.AddStream(&out)?;

            let inp = MFCreateMediaType()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            writer.SetInputMediaType(stream, &inp, None)?;
            writer.BeginWriting()?;
            Ok(Mp4Writer { writer, stream, frame_bytes: (width * height * 4) as usize, frame_duration: 10_000_000 / fps.max(1) as i64 })
        }
    }

    /// Append one frame shown at `timestamp` since the start of the recording.
    pub fn write_frame(&mut self, bgra: &[u8], timestamp: Duration) -> Result<()> {
        if bgra.len() < self.frame_bytes {
            return Err(err("frame too small"));
        }
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.frame_bytes as u32)?;
            let mut dst: *mut u8 = std::ptr::null_mut();
            buffer.Lock(&mut dst, None, None)?;
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), dst, self.frame_bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.frame_bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((timestamp.as_nanos() / 100) as i64)?;
            sample.SetSampleDuration(self.frame_duration)?;
            self.writer.WriteSample(self.stream, &sample)
        }
    }

    /// Flush the encoder and close the file.
    pub fn finish(self) -> Result<()> {
        unsafe {
            self.writer.Finalize()?;
            MFShutdown()
        }
    }
}

/// Decode the first video frame at or after `at` and return it top-down (debug aid).
pub fn read_frame(path: &str, at: Duration) -> Result<Image> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let attrs = {
            let mut a = None;
            MFCreateAttributes(&mut a, 1)?;
            a.ok_or_else(|| err("MFCreateAttributes"))?
        };
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let p = wide(path);
        let reader = MFCreateSourceReaderFromURL(PCWSTR(p.as_ptr()), &attrs)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &want)?;
        let actual = reader.GetCurrentMediaType(stream)?;
        let size = actual.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (w, h) = ((size >> 32) as u32, (size & 0xffff_ffff) as u32);
        // Negative stride means the decoder hands us bottom-up rows.
        let stride = actual.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32 * 4);
        let target = (at.as_nanos() / 100) as i64;
        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err(err("end of stream before the requested time"));
            }
            let Some(sample) = sample else { continue };
            if ts < target {
                continue;
            }
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut src: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut src, None, Some(&mut len))?;
            let row = (w * 4) as usize;
            let abs_stride = stride.unsigned_abs() as usize;
            let mut img = Image::new(w, h);
            let data = std::slice::from_raw_parts(src, len as usize);
            for y in 0..h as usize {
                let sy = if stride < 0 { h as usize - 1 - y } else { y };
                let off = sy * abs_stride;
                if off + row <= data.len() {
                    img.bgra[y * row..(y + 1) * row].copy_from_slice(&data[off..off + row]);
                }
            }
            buffer.Unlock()?;
            for px in img.bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            let _ = MFShutdown();
            return Ok(img);
        }
    }
}
