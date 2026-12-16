//! Direct2D / DirectWrite / WIC factories and small drawing helpers.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::image::Image;

thread_local! {
    // `ManuallyDrop`: the factories must never be released by the thread-local destructor at process
    // exit, when COM and the graphics DLLs may already be torn down (crashes with STATUS_INVALID_PARAMETER
    // on recent toolchains). They are released explicitly by `release_factories`; anything left at exit
    // is reclaimed by the OS.
    static FACTORIES: std::cell::RefCell<Option<std::mem::ManuallyDrop<Factories>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with the factories, creating them on first use after start-up or after `release_factories`.
fn with_factories<T>(f: impl FnOnce(&Factories) -> T) -> T {
    FACTORIES.with(|cell| {
        let mut slot = cell.borrow_mut();
        let fac = slot.get_or_insert_with(|| std::mem::ManuallyDrop::new(Factories::new().expect("graphics factories")));
        f(fac)
    })
}

/// Drop the Direct2D / DirectWrite / WIC factories so the graphics stack can free its memory
/// while the app idles in the tray. They are recreated transparently on the next use.
pub fn release_factories() {
    FACTORIES.with(|cell| {
        if let Some(mut fac) = cell.borrow_mut().take() {
            unsafe { std::mem::ManuallyDrop::drop(&mut fac) }
        }
    });
    unsafe {
        // Let COM unload the in-process servers (WIC and friends) that no longer have objects alive.
        CoFreeUnusedLibraries();
    }
}

struct Factories {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
}

impl Factories {
    fn new() -> Result<Self> {
        unsafe {
            // Tests and helper threads may not have initialised COM yet; this is a no-op otherwise.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Factories { d2d, dwrite, wic })
        }
    }
}

pub fn d2d() -> ID2D1Factory {
    with_factories(|f| f.d2d.clone())
}
pub fn dwrite() -> IDWriteFactory {
    with_factories(|f| f.dwrite.clone())
}
pub fn wic() -> IWICImagingFactory {
    with_factories(|f| f.wic.clone())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub f32, pub f32, pub f32, pub f32);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
    }
    pub const fn with_alpha(self, a: f32) -> Self {
        Color(self.0, self.1, self.2, a)
    }
    pub fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.0, g: self.1, b: self.2, a: self.3 }
    }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}
pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}
pub fn translate(x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: x, M32: y }
}
pub fn scale_translate(s: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: x, M32: y }
}
pub fn identity() -> Matrix3x2 {
    translate(0.0, 0.0)
}
/// Rotation by `degrees` (clockwise on screen) around the point (`cx`, `cy`).
pub fn rotate_about(degrees: f32, cx: f32, cy: f32) -> Matrix3x2 {
    let (s, c) = degrees.to_radians().sin_cos();
    Matrix3x2 { M11: c, M12: s, M21: -s, M22: c, M31: cx - cx * c + cy * s, M32: cy - cx * s - cy * c }
}

fn rt_props(alpha: D2D1_ALPHA_MODE) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    }
}

pub fn create_hwnd_target(hwnd: HWND, w: u32, h: u32) -> Result<ID2D1HwndRenderTarget> {
    unsafe {
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U { width: w, height: h },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        d2d().CreateHwndRenderTarget(&rt_props(D2D1_ALPHA_MODE_IGNORE), &hp)
    }
}

/// Software render target backed by a WIC bitmap, used to flatten documents.
pub fn create_wic_target(w: u32, h: u32) -> Result<(IWICBitmap, ID2D1RenderTarget)> {
    unsafe {
        let bmp = wic().CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let rt = d2d().CreateWicBitmapRenderTarget(&bmp, &rt_props(D2D1_ALPHA_MODE_PREMULTIPLIED))?;
        Ok((bmp, rt))
    }
}

/// Read back the pixels of a WIC bitmap as BGRA with alpha forced opaque.
pub fn wic_bitmap_to_image(bmp: &IWICBitmap, w: u32, h: u32) -> Result<Image> {
    let mut img = wic_bitmap_pixels(bmp, w, h)?;
    for px in img.bgra.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    Ok(img)
}

/// Read back the pixels of a WIC bitmap as-is (premultiplied BGRA for targets from `create_wic_target`).
pub fn wic_bitmap_pixels(bmp: &IWICBitmap, w: u32, h: u32) -> Result<Image> {
    unsafe {
        let rc = WICRect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
        let lock = bmp.Lock(&rc, WICBitmapLockRead.0 as u32)?;
        let stride = lock.GetStride()? as usize;
        let mut size = 0u32;
        let mut data: *mut u8 = std::ptr::null_mut();
        lock.GetDataPointer(&mut size, &mut data)?;
        let src = std::slice::from_raw_parts(data, size as usize);
        let mut img = Image::new(w, h);
        let row = (w * 4) as usize;
        for y in 0..h as usize {
            img.bgra[y * row..(y + 1) * row].copy_from_slice(&src[y * stride..y * stride + row]);
        }
        Ok(img)
    }
}

pub fn bitmap_from_image(rt: &ID2D1RenderTarget, img: &Image) -> Result<ID2D1Bitmap> {
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        rt.CreateBitmap(
            D2D_SIZE_U { width: img.width, height: img.height },
            Some(img.bgra.as_ptr() as *const _),
            img.width * 4,
            &props,
        )
    }
}

pub fn solid_brush(rt: &ID2D1RenderTarget, c: Color) -> Result<ID2D1SolidColorBrush> {
    unsafe { rt.CreateSolidColorBrush(&c.d2d(), None) }
}

/// Flat ends, round joins: a highlighter mark.
pub fn flat_stroke_style() -> Result<ID2D1StrokeStyle> {
    unsafe {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_FLAT,
            endCap: D2D1_CAP_STYLE_FLAT,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        d2d().CreateStrokeStyle(&props, None)
    }
}

pub fn round_stroke_style() -> Result<ID2D1StrokeStyle> {
    unsafe {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        d2d().CreateStrokeStyle(&props, None)
    }
}

pub fn text_format(size: f32, bold: bool) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dwrite().CreateTextFormat(
            w!("Segoe UI"),
            None,
            if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("ja-jp"),
        )?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    }
}

pub fn text_format_centered(size: f32, bold: bool) -> Result<IDWriteTextFormat> {
    let f = text_format(size, bold)?;
    unsafe {
        f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    }
    Ok(f)
}

pub fn draw_text(rt: &ID2D1RenderTarget, text: &str, fmt: &IDWriteTextFormat, r: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
    let w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(&w, fmt, &r, brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    }
}

/// Width in DIPs of `text` laid out with `fmt`.
pub fn measure_text(text: &str, fmt: &IDWriteTextFormat) -> f32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite().CreateTextLayout(&w, fmt, 4096.0, 4096.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { 0.0 }
    }
}

/// Filled pie slice of radius `r` starting at 12 o'clock and sweeping clockwise by `frac` of a turn.
pub fn pie_geometry(cx: f32, cy: f32, r: f32, frac: f32) -> Result<ID2D1PathGeometry> {
    let th = frac.clamp(0.0, 1.0) * std::f32::consts::TAU;
    unsafe {
        let geo = d2d().CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(v2(cx, cy), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(v2(cx, cy - r));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: v2(cx + r * th.sin(), cy - r * th.cos()),
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if th > std::f32::consts::PI { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geo)
    }
}

/// Push a premultiplied-BGRA WIC bitmap to a `WS_EX_LAYERED` window with per-pixel alpha.
pub fn update_layered_window(hwnd: HWND, bmp: &IWICBitmap, w: u32, h: u32) -> Result<()> {
    unsafe {
        let rc = WICRect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
        let lock = bmp.Lock(&rc, WICBitmapLockRead.0 as u32)?;
        let stride = lock.GetStride()? as usize;
        let mut size = 0u32;
        let mut data: *mut u8 = std::ptr::null_mut();
        lock.GetDataPointer(&mut size, &mut data)?;
        let src = std::slice::from_raw_parts(data, size as usize);
        update_layered_pixels(hwnd, src, stride, w, h)
    }
}

/// Push premultiplied BGRA rows (top-down, `stride` bytes apart) to a `WS_EX_LAYERED` window.
pub fn update_layered_pixels(hwnd: HWND, src: &[u8], stride: usize, w: u32, h: u32) -> Result<()> {
    use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
    use windows::Win32::Graphics::Gdi as gdi;
    use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
    unsafe {
        let bi = gdi::BITMAPINFO {
            bmiHeader: gdi::BITMAPINFOHEADER {
                biSize: std::mem::size_of::<gdi::BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: gdi::BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = gdi::GetDC(None);
        let mem = gdi::CreateCompatibleDC(Some(screen));
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let result = match gdi::CreateDIBSection(Some(mem), &bi, gdi::DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) => {
                let row = (w * 4) as usize;
                let dst = std::slice::from_raw_parts_mut(bits as *mut u8, row * h as usize);
                for y in 0..h as usize {
                    dst[y * row..(y + 1) * row].copy_from_slice(&src[y * stride..y * stride + row]);
                }
                let old = gdi::SelectObject(mem, dib.into());
                let blend = gdi::BLENDFUNCTION { BlendOp: gdi::AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: gdi::AC_SRC_ALPHA as u8 };
                let sz = SIZE { cx: w as i32, cy: h as i32 };
                let origin = POINT { x: 0, y: 0 };
                let r = UpdateLayeredWindow(hwnd, Some(screen), None, Some(&sz), Some(mem), Some(&origin), COLORREF(0), Some(&blend), ULW_ALPHA);
                gdi::SelectObject(mem, old);
                let _ = gdi::DeleteObject(dib.into());
                r
            }
            Err(e) => Err(e),
        };
        let _ = gdi::DeleteDC(mem);
        gdi::ReleaseDC(None, screen);
        result
    }
}

/// Closed, filled polygon geometry.
pub fn polygon_geometry(points: &[(f32, f32)]) -> Result<ID2D1PathGeometry> {
    unsafe {
        let geo = d2d().CreatePathGeometry()?;
        let sink = geo.Open()?;
        if let Some((&first, rest)) = points.split_first() {
            sink.BeginFigure(v2(first.0, first.1), D2D1_FIGURE_BEGIN_FILLED);
            let pts: Vec<Vector2> = rest.iter().map(|p| v2(p.0, p.1)).collect();
            sink.AddLines(&pts);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        Ok(geo)
    }
}

/// Build a polyline path geometry (device independent, reusable across targets).
pub fn polyline_geometry(points: &[(f32, f32)]) -> Result<ID2D1PathGeometry> {
    unsafe {
        let geo = d2d().CreatePathGeometry()?;
        let sink = geo.Open()?;
        if let Some((&first, rest)) = points.split_first() {
            sink.BeginFigure(v2(first.0, first.1), D2D1_FIGURE_BEGIN_HOLLOW);
            if rest.is_empty() {
                sink.AddLine(v2(first.0, first.1));
            } else {
                let pts: Vec<Vector2> = rest.iter().map(|p| v2(p.0, p.1)).collect();
                sink.AddLines(&pts);
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(geo)
    }
}
