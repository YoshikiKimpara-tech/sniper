//! Small always-on-top window showing the seconds left before a delayed capture.
//!
//! Drawn as a little alarm clock (bells, feet, blushing face) with per-pixel alpha, so only
//! the clock itself floats over the desktop. It wobbles left/right every second.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::gfx::{self, Color};
use crate::image::Image;
use crate::win::*;

pub const WM_APP_COUNTDOWN_SET: u32 = WM_APP + 20;

/// Window size in DIPs.
const WIN_W: f32 = 176.0;
const WIN_H: f32 = 176.0;

const BODY: Color = Color::rgb(255, 143, 160);
const BODY_DARK: Color = Color::rgb(201, 84, 108);
const FACE: Color = Color::rgb(255, 252, 246);
const MINT: Color = Color::rgb(168, 226, 206);
const TICK: Color = Color(0.33, 0.24, 0.31, 0.22);
const INK: Color = Color::rgb(84, 62, 78);
const BLUSH: Color = Color(1.0, 0.47, 0.60, 0.60);
const SHADOW: Color = Color(0.0, 0.0, 0.0, 0.18);

pub struct Countdown {
    remaining: u32,
    total: u32,
    scale: f32,
    fmt_big: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
}

pub fn show_countdown(seconds: u32) -> Result<HWND> {
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (w, h) = ((WIN_W * scale) as i32, (WIN_H * scale) as i32);
    let wa = work_area_at_cursor();
    let margin = (16.0 * scale) as i32;
    let state = Countdown::new(seconds, seconds.max(1), scale)?;
    let class = WindowClass::register::<Countdown>("SniperCountdown", IDC_ARROW, HICON::default(), HBRUSH::default());
    let hwnd = class.create(
        state,
        "Sniper",
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        WS_POPUP,
        wa.right - w - margin,
        wa.bottom - h - margin,
        w,
        h,
        None,
    )?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Paint the first frame through UpdateLayeredWindow.
        let _ = PostMessageW(Some(hwnd), WM_APP_COUNTDOWN_SET, WPARAM(seconds as usize), LPARAM(0));
    }
    Ok(hwnd)
}

/// Render the clock onto an opaque background (debug aid for `--selftest`).
pub fn preview(remaining: u32, total: u32, scale: f32) -> Result<Image> {
    let cd = Countdown::new(remaining, total, scale)?;
    let (w, h) = ((WIN_W * scale) as u32, (WIN_H * scale) as u32);
    let (bmp, rt) = gfx::create_wic_target(w, h)?;
    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&Color::rgb(96, 118, 146).d2d()));
        cd.draw(&rt, w as f32, h as f32)?;
        rt.EndDraw(None, None)?;
    }
    gfx::wic_bitmap_to_image(&bmp, w, h)
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE { point: gfx::v2(cx, cy), radiusX: rx, radiusY: ry }
}

impl Countdown {
    fn new(remaining: u32, total: u32, scale: f32) -> Result<Self> {
        Ok(Countdown {
            remaining,
            total,
            scale,
            fmt_big: gfx::text_format_centered(38.0 * scale, true)?,
            fmt_small: gfx::text_format_centered(12.0 * scale, false)?,
        })
    }

    /// Draw a frame with transparent background and push it to the layered window.
    fn render(&self, hwnd: HWND) {
        let (w, h) = client_size(hwnd);
        let Ok((bmp, rt)) = gfx::create_wic_target(w, h) else { return };
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&Color(0.0, 0.0, 0.0, 0.0).d2d()));
            let _ = self.draw(&rt, w as f32, h as f32);
            if rt.EndDraw(None, None).is_err() {
                return;
            }
        }
        let _ = gfx::update_layered_window(hwnd, &bmp, w, h);
    }

    fn draw(&self, rt: &ID2D1RenderTarget, w: f32, _h: f32) -> Result<()> {
        let s = self.scale;
        let r = w * 0.27;
        let (cx, cy) = (w / 2.0, r * 1.35 + 8.0 * s);
        let brush = gfx::solid_brush(rt, BODY)?;
        let round = gfx::round_stroke_style()?;
        unsafe {
            // Wobble: lean the whole clock a few degrees, alternating every second.
            let tilt = if self.remaining.is_multiple_of(2) { 6.0 } else { -6.0 };
            rt.SetTransform(&gfx::rotate_about(tilt, cx, cy));

            brush.SetColor(&SHADOW.d2d());
            rt.FillEllipse(&ellipse(cx + 2.0 * s, cy + 5.0 * s, r * 1.03, r * 1.03), &brush);

            // Feet.
            brush.SetColor(&BODY_DARK.d2d());
            for sx in [-1.0, 1.0] {
                rt.DrawLine(gfx::v2(cx + sx * 0.40 * r, cy + 0.80 * r), gfx::v2(cx + sx * 0.62 * r, cy + 1.15 * r), &brush, 0.11 * r, &round);
            }
            // Bells and the hammer button between them.
            for sx in [-1.0, 1.0] {
                let (bx, by) = (cx + sx * 0.60 * r, cy - 0.88 * r);
                brush.SetColor(&BODY.d2d());
                rt.FillEllipse(&ellipse(bx, by, 0.28 * r, 0.28 * r), &brush);
                brush.SetColor(&BODY_DARK.d2d());
                rt.DrawEllipse(&ellipse(bx, by, 0.28 * r, 0.28 * r), &brush, 0.05 * r, None);
            }
            brush.SetColor(&BODY_DARK.d2d());
            rt.DrawLine(gfx::v2(cx, cy - 0.95 * r), gfx::v2(cx, cy - 1.22 * r), &brush, 0.09 * r, &round);
            rt.FillEllipse(&ellipse(cx, cy - 1.26 * r, 0.11 * r, 0.11 * r), &brush);

            // Body and face.
            brush.SetColor(&BODY.d2d());
            rt.FillEllipse(&ellipse(cx, cy, r, r), &brush);
            brush.SetColor(&BODY_DARK.d2d());
            rt.DrawEllipse(&ellipse(cx, cy, r, r), &brush, 0.05 * r, None);
            brush.SetColor(&FACE.d2d());
            rt.FillEllipse(&ellipse(cx, cy, 0.78 * r, 0.78 * r), &brush);

            // Time left as a mint pie slice, shrinking clockwise from 12 o'clock.
            let frac = (self.remaining as f32 / self.total as f32).clamp(0.0, 1.0);
            brush.SetColor(&MINT.d2d());
            if frac >= 0.999 {
                rt.FillEllipse(&ellipse(cx, cy, 0.72 * r, 0.72 * r), &brush);
            } else if frac > 0.0 {
                let geo = gfx::pie_geometry(cx, cy, 0.72 * r, frac)?;
                rt.FillGeometry(&geo, &brush, None);
            }

            // Hour dots.
            brush.SetColor(&TICK.d2d());
            for i in 0..12 {
                let th = i as f32 / 12.0 * std::f32::consts::TAU;
                let (sn, cs) = th.sin_cos();
                let d = if i % 3 == 0 { 0.05 * r } else { 0.03 * r };
                rt.FillEllipse(&ellipse(cx + 0.64 * r * sn, cy - 0.64 * r * cs, d, d), &brush);
            }

            // Blushing cheeks.
            brush.SetColor(&BLUSH.d2d());
            for sx in [-1.0, 1.0] {
                rt.FillEllipse(&ellipse(cx + sx * 0.40 * r, cy + 0.30 * r, 0.13 * r, 0.085 * r), &brush);
            }

            // Seconds in the middle of the face.
            brush.SetColor(&INK.d2d());
            gfx::draw_text(rt, &self.remaining.to_string(), &self.fmt_big, gfx::rect(cx - r, cy - 0.6 * r, cx + r, cy + 0.5 * r), &brush);

            rt.SetTransform(&gfx::identity());

            // Caption in a dark pill under the clock.
            let text = "秒後にキャプチャ";
            let pw = gfx::measure_text(text, &self.fmt_small) + 24.0 * s;
            let ph = 24.0 * s;
            let y0 = cy + 1.22 * r + 10.0 * s;
            let pill = D2D1_ROUNDED_RECT { rect: gfx::rect(cx - pw / 2.0, y0, cx + pw / 2.0, y0 + ph), radiusX: ph / 2.0, radiusY: ph / 2.0 };
            brush.SetColor(&INK.with_alpha(0.92).d2d());
            rt.FillRoundedRectangle(&pill, &brush);
            brush.SetColor(&Color::rgb(255, 255, 255).d2d());
            gfx::draw_text(rt, text, &self.fmt_small, pill.rect, &brush);
        }
        Ok(())
    }
}

impl Window for Countdown {
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    BeginPaint(hwnd, &mut ps);
                }
                self.render(hwnd);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_APP_COUNTDOWN_SET => {
                self.remaining = wp.0 as u32;
                self.render(hwnd);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
