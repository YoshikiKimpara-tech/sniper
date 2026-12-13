//! The application icon: a pair of cute pink-handled scissors, drawn with Direct2D.
//!
//! `sniper.exe --make-icon assets/sniper.ico` renders it at every size into an .ico that
//! build.rs embeds as resource 1. At run time the icon is loaded from that resource, with a
//! live render as the fallback when the executable was built without it.

use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::gfx::{self, Color};
use crate::image::Image;
use crate::win::{err, hinstance};

const PINK: Color = Color::rgb(255, 143, 160);
const PINK_LIGHT: Color = Color::rgb(255, 214, 222);
const BLADE: Color = Color::rgb(238, 242, 248);
const INK: Color = Color::rgb(84, 62, 78);

/// Sizes stored in the .ico (Explorer, taskbar, tray and alt-tab pick the closest one).
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// Load the icon from the embedded resource at the system small/large icon size.
pub fn load(small: bool) -> HICON {
    unsafe {
        let (cx, cy) = if small {
            (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON))
        } else {
            (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
        };
        if let Ok(h) = LoadImageW(Some(hinstance()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR | LR_SHARED) {
            return HICON(h.0);
        }
        render_hicon(cx.max(16) as u32)
    }
}

/// Render the scissors at `size` pixels as premultiplied BGRA.
pub fn render(size: u32) -> Result<Image> {
    let (bmp, rt) = gfx::create_wic_target(size, size)?;
    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&Color(0.0, 0.0, 0.0, 0.0).d2d()));
        draw(&rt, size as f32)?;
        rt.EndDraw(None, None)?;
    }
    gfx::wic_bitmap_pixels(&bmp, size, size)
}

/// Write a multi-size .ico (PNG-compressed frames). With `preview_dir`, also dump each size as PNG.
pub fn write_ico(path: &str, preview_dir: Option<&str>) -> Result<()> {
    let mut frames = Vec::new();
    for &sz in &ICO_SIZES {
        let mut img = render(sz)?;
        unpremultiply(&mut img);
        if let Some(dir) = preview_dir {
            img.save_png(&format!("{dir}/icon{sz}.png"))?;
        }
        frames.push((sz, img.encode_png()?));
    }
    let n = frames.len();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(n as u16).to_le_bytes());
    let mut offset = 6 + 16 * n;
    for (sz, png) in &frames {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in &frames {
        out.extend_from_slice(png);
    }
    std::fs::write(path, out).map_err(|e| err(&format!("write {path}: {e}")))
}

fn unpremultiply(img: &mut Image) {
    for px in img.bgra.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

fn render_hicon(size: u32) -> HICON {
    let Ok(img) = render(size) else { return HICON::default() };
    let n = size as i32;
    unsafe {
        let color = CreateBitmap(n, n, 1, 32, Some(img.bgra.as_ptr() as *const _));
        let mask = CreateBitmap(n, n, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

fn ellipse(cx: f32, cy: f32, r: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point: gfx::v2(cx, cy), radiusX: r, radiusY: r }
}

/// Scissors pointing up, slightly open, on an `s` × `s` canvas. Dark outlines keep the
/// shape readable on both light and dark backgrounds.
fn draw(rt: &ID2D1RenderTarget, s: f32) -> Result<()> {
    let brush = gfx::solid_brush(rt, INK)?;
    let round = gfx::round_stroke_style()?;
    let ow = 0.045 * s;
    let (px, py) = (0.5 * s, 0.50 * s);
    let handles: Vec<(f32, f32)> = [-1.0f32, 1.0].iter().map(|sx| (0.5 * s + sx * 0.21 * s, 0.78 * s)).collect();
    let (ro, ri) = (0.155 * s, 0.07 * s);
    let mut blades = Vec::new();
    for sx in [-1.0f32, 1.0] {
        let (tx, ty) = (0.5 * s + sx * 0.21 * s, 0.05 * s);
        let (dx, dy) = (tx - px, ty - py);
        let len = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / len, dy / len);
        let (nx, ny) = (-uy, ux);
        let hw = 0.10 * s;
        let geo = gfx::polygon_geometry(&[(px + nx * hw, py + ny * hw), (tx, ty), (px - nx * hw, py - ny * hw)])?;
        blades.push((geo, ux, uy, nx * sx, ny * sx));
    }
    unsafe {
        // Struts from the pivot to each ring (they sit behind everything else).
        for &(cx, cy) in &handles {
            let (dx, dy) = (px - cx, py - cy);
            let len = (dx * dx + dy * dy).sqrt();
            let (ex, ey) = (cx + dx / len * ro * 0.9, cy + dy / len * ro * 0.9);
            brush.SetColor(&INK.d2d());
            rt.DrawLine(gfx::v2(px, py), gfx::v2(ex, ey), &brush, 0.10 * s + ow * 2.0, &round);
            brush.SetColor(&PINK.d2d());
            rt.DrawLine(gfx::v2(px, py), gfx::v2(ex, ey), &brush, 0.10 * s, &round);
        }
        // Blades: outlines first, then both fills, so the crossing stays clean.
        brush.SetColor(&INK.d2d());
        for (geo, ..) in &blades {
            rt.DrawGeometry(geo, &brush, ow * 2.0, &round);
        }
        brush.SetColor(&BLADE.d2d());
        for (geo, ..) in &blades {
            rt.FillGeometry(geo, &brush, None);
        }
        brush.SetColor(&Color::rgb(255, 255, 255).d2d());
        for (_, ux, uy, nx, ny) in &blades {
            let (ox, oy) = (nx * 0.04 * s, ny * 0.04 * s);
            rt.DrawLine(
                gfx::v2(px + ux * 0.18 * s + ox, py + uy * 0.18 * s + oy),
                gfx::v2(px + ux * 0.38 * s + ox, py + uy * 0.38 * s + oy),
                &brush,
                0.03 * s,
                &round,
            );
        }
        // Rings with a transparent hole and a small highlight.
        let mid = (ro + ri) / 2.0;
        for &(cx, cy) in &handles {
            brush.SetColor(&INK.d2d());
            rt.DrawEllipse(&ellipse(cx, cy, mid), &brush, ro - ri + ow * 2.0, None);
            brush.SetColor(&PINK.d2d());
            rt.DrawEllipse(&ellipse(cx, cy, mid), &brush, ro - ri, None);
            brush.SetColor(&PINK_LIGHT.d2d());
            rt.FillEllipse(&ellipse(cx - 0.08 * s, cy - 0.08 * s, 0.026 * s), &brush);
        }
        // Pivot screw.
        brush.SetColor(&INK.d2d());
        rt.FillEllipse(&ellipse(px, py, 0.075 * s), &brush);
        brush.SetColor(&PINK_LIGHT.d2d());
        rt.FillEllipse(&ellipse(px - 0.02 * s, py - 0.02 * s, 0.028 * s), &brush);
        // A four-point sparkle by the blade tips (too small to read below 24 px).
        if s >= 24.0 {
            let (kx, ky, kr) = (0.86 * s, 0.16 * s, 0.09 * s);
            let pts: Vec<(f32, f32)> = (0..8)
                .map(|i| {
                    let th = i as f32 / 8.0 * std::f32::consts::TAU;
                    let r = if i % 2 == 0 { kr } else { kr * 0.28 };
                    (kx + r * th.sin(), ky - r * th.cos())
                })
                .collect();
            let star = gfx::polygon_geometry(&pts)?;
            brush.SetColor(&INK.d2d());
            rt.DrawGeometry(&star, &brush, ow * 1.4, &round);
            brush.SetColor(&Color::rgb(255, 255, 255).d2d());
            rt.FillGeometry(&star, &brush, None);
        }
    }
    Ok(())
}
