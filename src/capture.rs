//! Screen capture via GDI BitBlt into a DIB section.

use windows::Win32::Graphics::Gdi::*;
use windows::core::*;

use crate::image::Image;
use crate::win::{err, virtual_screen};

/// A capture of the whole virtual screen plus its origin in screen coordinates.
pub struct ScreenCapture {
    pub image: Image,
    pub origin: (i32, i32),
}

pub fn capture_virtual_screen() -> Result<ScreenCapture> {
    let vs = virtual_screen();
    let w = (vs.right - vs.left).max(1);
    let h = (vs.bottom - vs.top).max(1);
    let image = capture_rect(vs.left, vs.top, w as u32, h as u32)?;
    Ok(ScreenCapture { image, origin: (vs.left, vs.top) })
}

pub fn capture_rect(x: i32, y: i32, w: u32, h: u32) -> Result<Image> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(err("GetDC"));
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let result = (|| -> Result<Image> {
            let hbm = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(mem, HGDIOBJ(hbm.0));
            let blit = BitBlt(mem, 0, 0, w as i32, h as i32, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
            // GdiFlush makes sure the DIB bits are populated before we read them.
            let _ = GdiFlush();
            let mut img = Image::new(w, h);
            if blit.is_ok() && !bits.is_null() {
                let src = std::slice::from_raw_parts(bits as *const u8, img.bgra.len());
                img.bgra.copy_from_slice(src);
                for px in img.bgra.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            blit?;
            Ok(img)
        })();
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        result
    }
}
