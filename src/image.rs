//! CPU-side BGRA images: cropping, downsampling, pixelation, PNG codec (WIC)
//! and clipboard export.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::*;

use crate::gfx;
use crate::win::{err, wide};

#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Top-down rows, 4 bytes per pixel (B, G, R, A), stride = width * 4.
    pub bgra: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Image { width, height, bgra: vec![0; (width * height * 4) as usize] }
    }

    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }

    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Image {
        let x = x.min(self.width);
        let y = y.min(self.height);
        let w = w.min(self.width - x);
        let h = h.min(self.height - y);
        let mut out = Image::new(w, h);
        let src_stride = self.stride();
        let dst_stride = out.stride();
        for row in 0..h as usize {
            let s = (y as usize + row) * src_stride + x as usize * 4;
            out.bgra[row * dst_stride..(row + 1) * dst_stride].copy_from_slice(&self.bgra[s..s + dst_stride]);
        }
        out
    }

    /// Box-filter downsample so the longest side is at most `max_side`.
    pub fn thumbnail(&self, max_side: u32) -> Image {
        let scale = (self.width.max(self.height) as f32 / max_side as f32).max(1.0);
        let tw = ((self.width as f32 / scale).round() as u32).max(1);
        let th = ((self.height as f32 / scale).round() as u32).max(1);
        let mut out = Image::new(tw, th);
        for ty in 0..th {
            let y0 = (ty as f32 * scale) as u32;
            let y1 = (((ty + 1) as f32 * scale) as u32).clamp(y0 + 1, self.height);
            for tx in 0..tw {
                let x0 = (tx as f32 * scale) as u32;
                let x1 = (((tx + 1) as f32 * scale) as u32).clamp(x0 + 1, self.width);
                let avg = self.average(x0, y0, x1, y1);
                let o = ((ty * tw + tx) * 4) as usize;
                out.bgra[o..o + 4].copy_from_slice(&avg);
            }
        }
        out
    }

    fn average(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> [u8; 4] {
        let mut acc = [0u64; 3];
        let mut n = 0u64;
        let stride = self.stride();
        for y in y0..y1 {
            let row = y as usize * stride;
            for x in x0..x1 {
                let o = row + x as usize * 4;
                acc[0] += self.bgra[o] as u64;
                acc[1] += self.bgra[o + 1] as u64;
                acc[2] += self.bgra[o + 2] as u64;
                n += 1;
            }
        }
        if n == 0 {
            return [0, 0, 0, 255];
        }
        [(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8, 255]
    }

    /// Full-image pixelation with square blocks of `block` pixels.
    pub fn pixelated(&self, block: u32) -> Image {
        let block = block.max(2);
        let mut out = Image::new(self.width, self.height);
        let stride = self.stride();
        let mut by = 0;
        while by < self.height {
            let y1 = (by + block).min(self.height);
            let mut bx = 0;
            while bx < self.width {
                let x1 = (bx + block).min(self.width);
                let avg = self.average(bx, by, x1, y1);
                for y in by..y1 {
                    let row = y as usize * stride;
                    for x in bx..x1 {
                        let o = row + x as usize * 4;
                        out.bgra[o..o + 4].copy_from_slice(&avg);
                    }
                }
                bx = x1;
            }
            by = y1;
        }
        out
    }

    // ---- PNG ----------------------------------------------------------------

    pub fn encode_png(&self) -> Result<Vec<u8>> {
        unsafe {
            let stream = SHCreateMemStream(None).ok_or_else(|| err("SHCreateMemStream"))?;
            self.encode_png_to(&stream)?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let len = stat.cbSize as usize;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut buf = vec![0u8; len];
            let mut read = 0u32;
            stream.Read(buf.as_mut_ptr() as *mut _, len as u32, Some(&mut read)).ok()?;
            buf.truncate(read as usize);
            Ok(buf)
        }
    }

    pub fn save_png(&self, path: &str) -> Result<()> {
        unsafe {
            let wic = gfx::wic();
            let stream = wic.CreateStream()?;
            let p = wide(path);
            stream.InitializeFromFilename(PCWSTR(p.as_ptr()), GENERIC_WRITE.0)?;
            self.encode_png_to(&stream)
        }
    }

    fn encode_png_to(&self, stream: &IStream) -> Result<()> {
        unsafe {
            let wic = gfx::wic();
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(stream, WICBitmapEncoderNoCache)?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            let mut props = None;
            encoder.CreateNewFrame(&mut frame, &mut props)?;
            let frame = frame.ok_or_else(|| err("CreateNewFrame"))?;
            frame.Initialize(props.as_ref())?;
            frame.SetSize(self.width, self.height)?;
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut fmt)?;
            if fmt == GUID_WICPixelFormat32bppBGRA {
                frame.WritePixels(self.height, self.width * 4, &self.bgra)?;
            } else {
                // Encoder refused BGRA (should not happen for PNG); go through a converter.
                let src = wic.CreateBitmapFromMemory(self.width, self.height, &GUID_WICPixelFormat32bppBGRA, self.width * 4, &self.bgra)?;
                frame.WriteSource(&src, std::ptr::null())?;
            }
            frame.Commit()?;
            encoder.Commit()?;
            Ok(())
        }
    }

    pub fn decode_png(bytes: &[u8]) -> Result<Image> {
        unsafe {
            let wic = gfx::wic();
            let stream = SHCreateMemStream(Some(bytes)).ok_or_else(|| err("SHCreateMemStream"))?;
            let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let conv = wic.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let (mut w, mut h) = (0u32, 0u32);
            conv.GetSize(&mut w, &mut h)?;
            let mut img = Image::new(w, h);
            conv.CopyPixels(std::ptr::null(), w * 4, &mut img.bgra)?;
            Ok(img)
        }
    }

    // ---- Clipboard ----------------------------------------------------------

    /// Place the image on the clipboard as both CF_DIB and "PNG".
    pub fn copy_to_clipboard(&self, owner: HWND) -> Result<()> {
        let png = self.encode_png()?;
        unsafe {
            OpenClipboard(Some(owner))?;
            let result = (|| -> Result<()> {
                EmptyClipboard()?;
                // CF_DIB: BITMAPINFOHEADER followed by bottom-up BGRA rows.
                let header_len = std::mem::size_of::<BITMAPINFOHEADER>();
                let pixels_len = self.bgra.len();
                let hmem = GlobalAlloc(GMEM_MOVEABLE, header_len + pixels_len)?;
                let p = GlobalLock(hmem) as *mut u8;
                if p.is_null() {
                    return Err(err("GlobalLock"));
                }
                let hdr = BITMAPINFOHEADER {
                    biSize: header_len as u32,
                    biWidth: self.width as i32,
                    biHeight: self.height as i32,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: pixels_len as u32,
                    ..Default::default()
                };
                std::ptr::copy_nonoverlapping(&hdr as *const _ as *const u8, p, header_len);
                let stride = self.stride();
                let dst = std::slice::from_raw_parts_mut(p.add(header_len), pixels_len);
                for y in 0..self.height as usize {
                    let src_row = &self.bgra[y * stride..(y + 1) * stride];
                    let dst_y = self.height as usize - 1 - y;
                    dst[dst_y * stride..(dst_y + 1) * stride].copy_from_slice(src_row);
                }
                let _ = GlobalUnlock(hmem);
                SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(hmem.0)))?;

                let fmt = RegisterClipboardFormatW(w!("PNG"));
                if fmt != 0 {
                    let hpng = GlobalAlloc(GMEM_MOVEABLE, png.len())?;
                    let pp = GlobalLock(hpng) as *mut u8;
                    if !pp.is_null() {
                        std::ptr::copy_nonoverlapping(png.as_ptr(), pp, png.len());
                        let _ = GlobalUnlock(hpng);
                        SetClipboardData(fmt, Some(HANDLE(hpng.0)))?;
                    }
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_and_pixelate() {
        let mut img = Image::new(4, 4);
        for (i, px) in img.bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = i as u8;
            px[3] = 255;
        }
        let c = img.crop(1, 1, 2, 2);
        assert_eq!(c.width, 2);
        assert_eq!(c.bgra[0], 5);
        let p = img.pixelated(2);
        assert_eq!(p.bgra[0], (1 + 4 + 5) / 4);
        assert_eq!(p.bgra[4], p.bgra[0]);
    }

    #[test]
    fn thumbnail_size() {
        let img = Image::new(400, 200);
        let t = img.thumbnail(100);
        assert_eq!((t.width, t.height), (100, 50));
    }
}
