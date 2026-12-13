//! Launcher window: the app's visible "home", like the Snipping Tool toolbar. It is a normal
//! top-level window, so the exe can be pinned to the taskbar, and it starts captures and
//! recordings with buttons for people who do not want to remember the hotkeys.
//! Closing it only hides it; the app keeps running in the tray.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::app::{self, Shared, WM_APP_CAPTURE, WM_APP_LAUNCHER_HIDDEN};
use crate::gfx::{self, Color, rect, v2};
use crate::win::*;

pub const CLASS: &str = "SniperLauncher";

/// Posted by the app whenever a recording starts or stops: `wparam` = 1 while recording.
pub const WM_APP_LAUNCHER_STATE: u32 = WM_APP + 40;
/// Internal: the delay menu picked `wparam` seconds.
const WM_APP_LAUNCHER_DELAY: u32 = WM_APP + 41;
/// `WM_MOUSELEAVE` lives in the Controls feature of the `windows` crate; defined here to avoid pulling it in.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Client size in DIPs.
const W: f32 = 612.0;
const H: f32 = 116.0;

const BG: Color = Color::rgb(43, 43, 43);
const BUTTON: Color = Color::rgb(60, 60, 60);
const BUTTON_HOVER: Color = Color::rgb(76, 76, 76);
const ACCENT: Color = Color::rgb(41, 98, 170);
const ACCENT_HOVER: Color = Color::rgb(56, 118, 196);
const REC: Color = Color::rgb(229, 57, 53);
const REC_ACTIVE: Color = Color::rgb(140, 44, 42);
const REC_ACTIVE_HOVER: Color = Color::rgb(165, 52, 50);
const INK: Color = Color::rgb(235, 235, 235);
const MUTED: Color = Color::rgb(150, 150, 150);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Capture,
    Record,
    Delay,
    Editor,
    Settings,
}

struct Launcher {
    shared: Rc<RefCell<Shared>>,
    main: HWND,
    ui: f32,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    style: Option<ID2D1StrokeStyle>,
    /// Created together with the render target: the app may release the DirectWrite factory
    /// while the launcher is hidden, which invalidates formats made earlier.
    fonts: Option<(IDWriteTextFormat, IDWriteTextFormat)>,
    retried: bool,
    delay: u32,
    recording: bool,
    hover: Option<Button>,
    tracking: bool,
    deferred: Vec<Deferred>,
}

fn fonts(ui: f32) -> Result<(IDWriteTextFormat, IDWriteTextFormat)> {
    let hint = gfx::text_format(11.5 * ui, false)?;
    unsafe {
        hint.SetParagraphAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    }
    Ok((gfx::text_format_centered(14.0 * ui, true)?, hint))
}

/// Create the (initially hidden) launcher window centred on the monitor under the cursor.
pub fn create(shared: Rc<RefCell<Shared>>, main: HWND) -> Result<HWND> {
    let ui = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let delay = shared.borrow().settings.default_delay;
    let state = Launcher {
        shared,
        main,
        ui,
        rt: None,
        brush: None,
        style: None,
        fonts: None,
        retried: false,
        delay,
        recording: false,
        hover: None,
        tracking: false,
        deferred: Vec::new(),
    };
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut rc = RECT { left: 0, top: 0, right: (W * ui) as i32, bottom: (H * ui) as i32 };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE::default(), (96.0 * ui) as u32);
    }
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    let wa = work_area_at_cursor();
    let x = wa.left + (wa.right - wa.left - w) / 2;
    let y = wa.top + (wa.bottom - wa.top - h) / 2;
    let class = WindowClass::register::<Launcher>(CLASS, IDC_ARROW, app::app_icon(), HBRUSH::default());
    class.create(state, "Sniper", WINDOW_EX_STYLE::default(), style, x, y, w, h, None)
}

fn contains(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

impl Launcher {
    fn buttons(&self) -> [(Button, D2D_RECT_F); 5] {
        let s = self.ui;
        let (top, bottom) = (16.0 * s, 68.0 * s);
        let row = |l: f32, w: f32| rect(l * s, top, (l + w) * s, bottom);
        [
            (Button::Capture, row(16.0, 176.0)),
            (Button::Record, row(202.0, 160.0)),
            (Button::Delay, row(372.0, 126.0)),
            (Button::Editor, row(508.0, 40.0)),
            (Button::Settings, row(556.0, 40.0)),
        ]
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        self.buttons().iter().find(|(_, r)| contains(r, x, y)).map(|(b, _)| *b)
    }

    fn delay_label(&self) -> String {
        match self.delay {
            0 => "遅延: なし".into(),
            n => format!("遅延: {n} 秒"),
        }
    }

    fn ensure_target(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
        let (w, h) = client_size(hwnd);
        if let Some(rt) = &self.rt {
            let size = unsafe { rt.GetPixelSize() };
            if size.width != w || size.height != h {
                unsafe {
                    let _ = rt.Resize(&D2D_SIZE_U { width: w, height: h });
                }
            }
        } else {
            let rt = gfx::create_hwnd_target(hwnd, w, h).ok()?;
            self.brush = gfx::solid_brush(&rt, INK).ok();
            self.style = gfx::round_stroke_style().ok();
            self.fonts = fonts(self.ui).ok();
            self.rt = Some(rt);
        }
        self.rt.clone()
    }

    fn release_target(&mut self) {
        self.rt = None;
        self.brush = None;
        self.style = None;
        self.fonts = None;
    }

    fn paint(&mut self, hwnd: HWND) {
        let Some(rt) = self.ensure_target(hwnd) else { return };
        let (Some(b), Some(st), Some((fmt_button, fmt_hint))) = (self.brush.clone(), self.style.clone(), self.fonts.clone()) else { return };
        let s = self.ui;
        let (hk, rhk) = {
            let sh = self.shared.borrow();
            (sh.settings.hotkey.clone(), sh.settings.record_hotkey.clone())
        };
        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&gfx::identity());
            rt.Clear(Some(&BG.d2d()));
            for (id, r) in self.buttons() {
                let hover = self.hover == Some(id);
                let fill = match id {
                    Button::Capture => {
                        if hover {
                            ACCENT_HOVER
                        } else {
                            ACCENT
                        }
                    }
                    Button::Record if self.recording => {
                        if hover {
                            REC_ACTIVE_HOVER
                        } else {
                            REC_ACTIVE
                        }
                    }
                    _ => {
                        if hover {
                            BUTTON_HOVER
                        } else {
                            BUTTON
                        }
                    }
                };
                let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 8.0 * s, radiusY: 8.0 * s };
                b.SetColor(&fill.d2d());
                rt.FillRoundedRectangle(&rr, &b);
                let cy = (r.top + r.bottom) / 2.0;
                b.SetColor(&INK.d2d());
                match id {
                    Button::Capture => {
                        self.icon_capture(&rt, &b, r.left + 26.0 * s, cy);
                        gfx::draw_text(&rt, "新規キャプチャ", &fmt_button, rect(r.left + 40.0 * s, r.top, r.right, r.bottom), &b);
                    }
                    Button::Record => {
                        let cx = r.left + 24.0 * s;
                        if self.recording {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: rect(cx - 6.0 * s, cy - 6.0 * s, cx + 6.0 * s, cy + 6.0 * s), radiusX: 2.0 * s, radiusY: 2.0 * s },
                                &b,
                            );
                            gfx::draw_text(&rt, "録画を停止", &fmt_button, rect(r.left + 36.0 * s, r.top, r.right, r.bottom), &b);
                        } else {
                            b.SetColor(&REC.d2d());
                            rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 6.5 * s, radiusY: 6.5 * s }, &b);
                            b.SetColor(&INK.d2d());
                            gfx::draw_text(&rt, "録画を開始", &fmt_button, rect(r.left + 36.0 * s, r.top, r.right, r.bottom), &b);
                        }
                    }
                    Button::Delay => {
                        self.icon_clock(&rt, &b, &st, r.left + 22.0 * s, cy);
                        gfx::draw_text(&rt, &self.delay_label(), &fmt_button, rect(r.left + 34.0 * s, r.top, r.right - 14.0 * s, r.bottom), &b);
                        // Small chevron hinting at the menu.
                        let (ax, ay) = (r.right - 14.0 * s, cy - 1.0 * s);
                        rt.DrawLine(v2(ax - 4.0 * s, ay - 2.0 * s), v2(ax, ay + 2.0 * s), &b, 1.6 * s, Some(&st));
                        rt.DrawLine(v2(ax, ay + 2.0 * s), v2(ax + 4.0 * s, ay - 2.0 * s), &b, 1.6 * s, Some(&st));
                    }
                    Button::Editor => self.icon_editor(&rt, &b, (r.left + r.right) / 2.0, cy),
                    Button::Settings => self.icon_gear(&rt, &b, (r.left + r.right) / 2.0, cy),
                }
            }
            b.SetColor(&MUTED.d2d());
            let hint = format!("{hk} キャプチャ  /  {rhk} 録画      閉じてもトレイに常駐します");
            gfx::draw_text(&rt, &hint, &fmt_hint, rect(18.0 * s, 78.0 * s, W * s - 16.0 * s, 104.0 * s), &b);
            if rt.EndDraw(None, None).is_err() {
                // Device lost: rebuild everything and paint once more.
                self.release_target();
                if !self.retried {
                    self.retried = true;
                    invalidate(hwnd);
                }
            } else {
                self.retried = false;
            }
        }
    }

    /// Viewfinder corners with a shutter dot, matching the editor's capture button.
    fn icon_capture(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
        let s = self.ui;
        let (l, t, r, bt) = (cx - 9.0 * s, cy - 8.0 * s, cx + 9.0 * s, cy + 8.0 * s);
        let k = 5.0 * s;
        unsafe {
            for (x, y, dx, dy) in [(l, t, 1.0, 1.0), (r, t, -1.0, 1.0), (l, bt, 1.0, -1.0), (r, bt, -1.0, -1.0)] {
                rt.DrawLine(v2(x, y), v2(x + dx * k, y), b, 2.0 * s, None);
                rt.DrawLine(v2(x, y), v2(x, y + dy * k), b, 2.0 * s, None);
            }
            rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 3.0 * s, radiusY: 3.0 * s }, b);
        }
    }

    fn icon_clock(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, st: &ID2D1StrokeStyle, cx: f32, cy: f32) {
        let s = self.ui;
        let r = 6.5 * s;
        let cy = cy + 1.0 * s;
        unsafe {
            for sx in [-1.0, 1.0] {
                rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx + sx * 4.8 * s, cy - 6.2 * s), radiusX: 2.0 * s, radiusY: 2.0 * s }, b);
            }
            rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, b, 1.8 * s, None);
            rt.DrawLine(v2(cx, cy), v2(cx, cy - 4.0 * s), b, 1.8 * s, Some(st));
            rt.DrawLine(v2(cx, cy), v2(cx + 3.0 * s, cy + 1.8 * s), b, 1.8 * s, Some(st));
        }
    }

    /// Picture frame with a mountain: opens the editor / history.
    fn icon_editor(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
        let s = self.ui;
        unsafe {
            let rr = D2D1_ROUNDED_RECT { rect: rect(cx - 9.0 * s, cy - 7.5 * s, cx + 9.0 * s, cy + 7.5 * s), radiusX: 2.0 * s, radiusY: 2.0 * s };
            rt.DrawRoundedRectangle(&rr, b, 1.8 * s, None);
            if let Ok(g) = gfx::polygon_geometry(&[(cx - 7.0 * s, cy + 5.5 * s), (cx - 2.0 * s, cy - 1.0 * s), (cx + 1.5 * s, cy + 3.0 * s), (cx + 4.0 * s, cy + 0.5 * s), (cx + 7.0 * s, cy + 5.5 * s)]) {
                rt.FillGeometry(&g, b, None);
            }
            rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx + 4.5 * s, cy - 3.5 * s), radiusX: 1.6 * s, radiusY: 1.6 * s }, b);
        }
    }

    fn icon_gear(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
        let s = self.ui;
        unsafe {
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (sa, ca) = a.sin_cos();
                rt.DrawLine(v2(cx + ca * 5.0 * s, cy + sa * 5.0 * s), v2(cx + ca * 9.0 * s, cy + sa * 9.0 * s), b, 2.6 * s, None);
            }
            rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 5.5 * s, radiusY: 5.5 * s }, b, 2.2 * s, None);
        }
    }

    fn on_button(&mut self, hwnd: HWND, id: Button) {
        let main = self.main;
        unsafe {
            match id {
                Button::Capture => {
                    let _ = PostMessageW(Some(main), WM_APP_CAPTURE, WPARAM(self.delay as usize), LPARAM(0));
                }
                Button::Record => {
                    let cmd = if self.recording { app::CMD_RECORD_STOP } else { app::CMD_RECORD };
                    let _ = PostMessageW(Some(main), WM_COMMAND, WPARAM(cmd), LPARAM(0));
                }
                Button::Editor => {
                    let _ = PostMessageW(Some(main), WM_COMMAND, WPARAM(app::CMD_OPEN_EDITOR), LPARAM(0));
                }
                Button::Settings => {
                    let _ = PostMessageW(Some(main), WM_COMMAND, WPARAM(app::CMD_SETTINGS), LPARAM(0));
                }
                Button::Delay => {
                    let r = self.buttons()[2].1;
                    let current = self.delay;
                    self.deferred.push(Deferred::Run(Box::new(move |hwnd| {
                        let Ok(menu) = CreatePopupMenu() else { return };
                        for (id, secs, label) in [(1usize, 0u32, w!("なし")), (2, 3, w!("3 秒後")), (3, 5, w!("5 秒後")), (4, 10, w!("10 秒後"))] {
                            let checked = if secs == current { MF_CHECKED } else { MF_UNCHECKED };
                            let _ = AppendMenuW(menu, MF_STRING | checked, id, label);
                        }
                        let mut pt = POINT { x: r.left as i32, y: r.bottom as i32 + 4 };
                        let _ = ClientToScreen(hwnd, &mut pt);
                        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None).0;
                        let _ = DestroyMenu(menu);
                        let delay = match cmd {
                            1 => 0,
                            2 => 3,
                            3 => 5,
                            4 => 10,
                            _ => return,
                        };
                        let _ = PostMessageW(Some(hwnd), WM_APP_LAUNCHER_DELAY, WPARAM(delay), LPARAM(0));
                    })));
                }
            }
        }
        invalidate(hwnd);
    }

    fn hide(&mut self, hwnd: HWND) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = PostMessageW(Some(self.main), WM_APP_LAUNCHER_HIDDEN, WPARAM(0), LPARAM(0));
        }
        self.hover = None;
        // Free the render target while hidden so the idle process stays small.
        self.release_target();
    }
}

impl Window for Launcher {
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
            WM_DPICHANGED => {
                self.ui = hiword(wp.0) as f32 / 96.0;
                self.release_target();
                let r = unsafe { *(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_SETCURSOR if loword(lp.0 as usize) as u32 == HTCLIENT => {
                let hand = self.hover.is_some();
                unsafe {
                    SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
                }
                Some(LRESULT(1))
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lp);
                let hover = self.button_at(x as f32, y as f32);
                if hover != self.hover {
                    self.hover = hover;
                    invalidate(hwnd);
                }
                if !self.tracking {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    self.tracking = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.take().is_some() {
                    invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lp);
                if let Some(id) = self.button_at(x as f32, y as f32) {
                    self.on_button(hwnd, id);
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                match wp.0 as u16 {
                    k if k == VK_ESCAPE.0 => self.hide(hwnd),
                    k if k == VK_RETURN.0 => self.on_button(hwnd, Button::Capture),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_LAUNCHER_STATE => {
                self.recording = wp.0 != 0;
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_LAUNCHER_DELAY => {
                self.delay = wp.0 as u32;
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_SHOWWINDOW => {
                if wp.0 == 0 {
                    self.release_target();
                }
                None
            }
            WM_CLOSE => {
                // Closing keeps the app in the tray; "終了" in the tray menu quits.
                self.hide(hwnd);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn deferred(&mut self) -> Vec<Deferred> {
        std::mem::take(&mut self.deferred)
    }
}
