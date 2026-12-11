//! Full-screen region selection overlay drawn over a frozen screenshot.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::app::{WM_APP_CANCELLED, WM_APP_CAPTURED, WM_APP_RECORD_REGION};
use crate::capture::ScreenCapture;
use crate::doc::{Document, Pt};
use crate::gfx::{self, Color, rect};
use crate::image::Image;
use crate::win::*;

/// What happens with the selected rectangle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    /// Crop the frozen screenshot and open the editor.
    Capture,
    /// Hand the screen rectangle to the recorder.
    Record,
}

pub struct Overlay {
    image: Image,
    main: HWND,
    mode: OverlayMode,
    origin: (i32, i32),
    block_setting: u32,
    rt: Option<ID2D1HwndRenderTarget>,
    bitmap: Option<ID2D1Bitmap>,
    brush: Option<ID2D1SolidColorBrush>,
    fmt: IDWriteTextFormat,
    start: Option<Pt>,
    cur: Pt,
    dragging: bool,
    notified: bool,
    primary_center_x: f32,
    deferred: Vec<Deferred>,
}

pub fn show_overlay(cap: ScreenCapture, main: HWND, block_setting: u32, mode: OverlayMode) -> Result<HWND> {
    let vs = virtual_screen();
    let primary_w = unsafe { GetSystemMetrics(SM_CXSCREEN) } as f32;
    let state = Overlay {
        image: cap.image,
        main,
        mode,
        origin: cap.origin,
        block_setting,
        rt: None,
        bitmap: None,
        brush: None,
        fmt: gfx::text_format(14.0, true)?,
        start: None,
        cur: (-1.0, -1.0),
        dragging: false,
        notified: false,
        primary_center_x: (-cap.origin.0) as f32 + primary_w / 2.0,
        deferred: Vec::new(),
    };
    let class = WindowClass::register::<Overlay>("SniperOverlay", IDC_CROSS, HICON::default(), HBRUSH::default());
    let hwnd = class.create(
        state,
        "Sniper",
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        WS_POPUP,
        vs.left,
        vs.top,
        vs.right - vs.left,
        vs.bottom - vs.top,
        None,
    )?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    Ok(hwnd)
}

impl Overlay {
    fn selection(&self) -> Option<(i32, i32, i32, i32)> {
        let s = self.start?;
        let (l, t) = (s.0.min(self.cur.0).round() as i32, s.1.min(self.cur.1).round() as i32);
        let (r, b) = (s.0.max(self.cur.0).round() as i32, s.1.max(self.cur.1).round() as i32);
        let l = l.clamp(0, self.image.width as i32);
        let t = t.clamp(0, self.image.height as i32);
        let r = r.clamp(0, self.image.width as i32);
        let b = b.clamp(0, self.image.height as i32);
        Some((l, t, r - l, b - t))
    }

    fn notify(&mut self, msg: u32, lp: LPARAM) {
        if !self.notified {
            self.notified = true;
            unsafe {
                let _ = PostMessageW(Some(self.main), msg, WPARAM(0), lp);
            }
        }
    }

    fn cancel(&mut self) {
        self.notify(WM_APP_CANCELLED, LPARAM(0));
        self.deferred.push(Deferred::Close);
    }

    fn finish(&mut self) {
        let Some((x, y, w, h)) = self.selection() else { return };
        if w < 2 || h < 2 {
            self.start = None;
            return;
        }
        if self.mode == OverlayMode::Record {
            let r = RECT { left: self.origin.0 + x, top: self.origin.1 + y, right: self.origin.0 + x + w, bottom: self.origin.1 + y + h };
            self.notify(WM_APP_RECORD_REGION, LPARAM(Box::into_raw(Box::new(r)) as isize));
            self.deferred.push(Deferred::Close);
            return;
        }
        let cropped
 = self.image.crop(x as u32, y as u32, w as u32, h as u32);
        match Document::new(&cropped, self.block_setting) {
            Ok(doc) => {
                let ptr = Box::into_raw(Box::new(doc));
                self.notify(WM_APP_CAPTURED, LPARAM(ptr as isize));
            }
            Err(e) => {
                message_box(&format!("キャプチャの処理に失敗しました: {e}"), "Sniper");
                self.notify(WM_APP_CANCELLED, LPARAM(0));
            }
        }
        self.deferred.push(Deferred::Close);
    }

    fn ensure_resources(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
        let (w, h) = client_size(hwnd);
        if self.rt.is_none() {
            let rt = gfx::create_hwnd_target(hwnd, w, h).ok()?;
            self.bitmap = gfx::bitmap_from_image(&rt, &self.image).ok();
            self.brush = gfx::solid_brush(&rt, Color::rgb(255, 255, 255)).ok();
            self.rt = Some(rt);
        }
        self.rt.clone()
    }

    fn paint(&mut self, hwnd: HWND) {
        let Some(rt) = self.ensure_resources(hwnd) else { return };
        let (Some(bitmap), Some(brush)) = (self.bitmap.clone(), self.brush.clone()) else { return };
        let (w, h) = (self.image.width as f32, self.image.height as f32);
        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&gfx::identity());
            rt.DrawBitmap(&bitmap, Some(&rect(0.0, 0.0, w, h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            brush.SetColor(&Color(0.0, 0.0, 0.0, 0.4).d2d());
            match self.selection() {
                Some((x, y, sw, sh)) if sw > 0 && sh > 0 => {
                    let (l, t, r, b) = (x as f32, y as f32, (x + sw) as f32, (y + sh) as f32);
                    rt.FillRectangle(&rect(0.0, 0.0, w, t), &brush);
                    rt.FillRectangle(&rect(0.0, b, w, h), &brush);
                    rt.FillRectangle(&rect(0.0, t, l, b), &brush);
                    rt.FillRectangle(&rect(r, t, w, b), &brush);
                    // Border: dark outer line + white inner line for contrast on any background.
                    brush.SetColor(&Color(0.0, 0.0, 0.0, 0.8).d2d());
                    rt.DrawRectangle(&rect(l - 1.5, t - 1.5, r + 1.5, b + 1.5), &brush, 1.0, None);
                    brush.SetColor(&Color::rgb(255, 255, 255).d2d());
                    rt.DrawRectangle(&rect(l - 0.5, t - 0.5, r + 0.5, b + 0.5), &brush, 1.0, None);
                    self.pill(&rt, &brush, &format!("{sw} × {sh}"), l, if t > 34.0 { t - 30.0 } else { t + 6.0 });
                }
                _ => {
                    rt.FillRectangle(&rect(0.0, 0.0, w, h), &brush);
                    if self.cur.0 >= 0.0 {
                        brush.SetColor(&Color(1.0, 1.0, 1.0, 0.5).d2d());
                        let (cx, cy) = (self.cur.0.round() + 0.5, self.cur.1.round() + 0.5);
                        rt.DrawLine(gfx::v2(cx, 0.0), gfx::v2(cx, h), &brush, 1.0, None);
                        rt.DrawLine(gfx::v2(0.0, cy), gfx::v2(w, cy), &brush, 1.0, None);
                    }
                    let hint = if self.mode == OverlayMode::Record { "ドラッグで録画する範囲を選択   Esc / 右クリックでキャンセル" } else { "ドラッグで範囲を選択   Esc / 右クリックでキャンセル" };
                    let tw = gfx::measure_text(hint, &self.fmt) + 28.0;
                    self.pill(&rt, &brush, hint, self.primary_center_x - tw / 2.0, 40.0);
                }
            }
            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                self.bitmap = None;
                self.brush = None;
            }
        }
    }

    fn pill(&self, rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush, text: &str, x: f32, y: f32) {
        let tw = gfx::measure_text(text, &self.fmt) + 28.0;
        let r = D2D1_ROUNDED_RECT { rect: rect(x, y, x + tw, y + 26.0), radiusX: 6.0, radiusY: 6.0 };
        unsafe {
            brush.SetColor(&Color(0.0, 0.0, 0.0, 0.72).d2d());
            rt.FillRoundedRectangle(&r, brush);
            brush.SetColor(&Color::rgb(255, 255, 255).d2d());
            gfx::draw_text(rt, text, &self.fmt, rect(x + 14.0, y + 3.0, x + tw, y + 26.0), brush);
        }
    }
}

impl Window for Overlay {
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    BeginPaint(hwnd, &mut ps);
                }
                self.paint(hwnd);
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SETCURSOR => {
                unsafe {
                    SetCursor(LoadCursorW(None, IDC_CROSS).ok());
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lp);
                self.start = Some((x as f32, y as f32));
                self.cur = (x as f32, y as f32);
                self.dragging = true;
                unsafe {
                    SetCapture(hwnd);
                }
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lp);
                self.cur = (x as f32, y as f32);
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.dragging {
                    self.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = lparam_xy(lp);
                    self.cur = (x as f32, y as f32);
                    self.finish();
                    invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                self.cancel();
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if wp.0 as u16 == VK_ESCAPE.0 {
                    self.cancel();
                }
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.notify(WM_APP_CANCELLED, LPARAM(0));
                None
            }
            _ => None,
        }
    }

    fn deferred(&mut self) -> Vec<Deferred> {
        std::mem::take(&mut self.deferred)
    }
}
