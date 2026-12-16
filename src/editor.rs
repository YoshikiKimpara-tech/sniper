//! Main window: capture / record buttons, annotation toolbar, canvas and history strip, all
//! drawn with Direct2D. Without a capture it shows big start buttons like Snipping Tool.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::Matrix3x2;

use crate::app::{CMD_RECORD, CMD_RECORD_STOP, Shared, WM_APP_CAPTURE, WM_APP_DOC_CHANGED, WM_APP_EDITOR_CLOSED, WM_APP_RECORD_STATE};
use crate::dialog;
use crate::doc::{self, Annotation, Kind, Pt, Tool};
use crate::gfx::{self, Color, rect, v2};
use crate::render::{DocResources, Painter, flatten};
use crate::win::*;

const WM_APP_EDITOR_TOAST: u32 = WM_APP + 30;
const TIMER_TOAST: usize = 1;

const COLORS: [Color; 6] = [
    Color::rgb(229, 57, 53),
    Color::rgb(255, 179, 0),
    Color::rgb(67, 160, 71),
    Color::rgb(30, 136, 229),
    Color::rgb(20, 20, 20),
    Color::rgb(255, 255, 255),
];
const WIDTHS: [f32; 3] = [2.0, 5.0, 10.0];
/// Highlighter marks are this much wider than the pen at the same width setting ...
const HIGHLIGHT_SCALE: f32 = 3.0;
/// ... and this translucent.
const HIGHLIGHT_ALPHA: f32 = 0.45;
const BG: Color = Color::rgb(43, 43, 43);
const BAR: Color = Color::rgb(30, 30, 30);
const HOVER: Color = Color::rgb(62, 62, 62);
const ACTIVE: Color = Color::rgb(41, 98, 170);
const ICON: Color = Color::rgb(225, 225, 225);
const MUTED: Color = Color::rgb(140, 140, 140);
const ACCENT: Color = Color::rgb(77, 148, 255);
const BUTTON: Color = Color::rgb(60, 60, 60);
const BUTTON_HOVER: Color = Color::rgb(76, 76, 76);
const ACTIVE_HOVER: Color = Color::rgb(56, 118, 196);
const REC: Color = Color::rgb(229, 57, 53);
const REC_ACTIVE: Color = Color::rgb(140, 44, 42);
const REC_ACTIVE_HOVER: Color = Color::rgb(165, 52, 50);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ButtonId {
    Tool(Tool),
    Color(usize),
    Width(usize),
    Undo,
    Redo,
    Copy,
    Save,
    Capture,
    Record,
    Delay,
}

enum Drag {
    Draw(Annotation),
    Erase,
}

/// Selection state that survives closing the editor window.
#[derive(Clone, Copy)]
pub struct EditorPrefs {
    pub tool: Tool,
    pub color_idx: usize,
    pub width_idx: usize,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        EditorPrefs { tool: Tool::Pen, color_idx: 0, width_idx: 1 }
    }
}


#[derive(Default, Clone, Copy)]
struct View {
    scale: f32,
    ox: f32,
    oy: f32,
    canvas: (f32, f32, f32, f32),
}

pub struct Editor {
    shared: Rc<RefCell<Shared>>,
    main: HWND,
    current: Option<u64>,
    rt: Option<ID2D1HwndRenderTarget>,
    painter: Option<Painter>,
    res: Option<DocResources>,
    thumbs: HashMap<u64, ID2D1Bitmap>,
    fmt_label: IDWriteTextFormat,
    fmt_small: IDWriteTextFormat,
    fmt_icon: IDWriteTextFormat,
    fmt_toast: IDWriteTextFormat,
    tool: Tool,
    color_idx: usize,
    width_idx: usize,
    pen_cursors: HashMap<usize, HCURSOR>,
    drag: Option<Drag>,
    mouse: Option<Pt>,
    hover: Option<ButtonId>,
    view: View,
    buttons: Vec<(ButtonId, D2D_RECT_F)>,
    /// Big start buttons shown on the canvas while there is no capture.
    empty_buttons: Vec<(ButtonId, D2D_RECT_F)>,
    /// A recording is running (the record button reads 停止).
    recording: bool,
    history_rects: Vec<(u64, D2D_RECT_F)>,
    ui: f32,
    toast: Option<String>,
    deferred: Vec<Deferred>,
}

pub fn create_editor(shared: Rc<RefCell<Shared>>, main: HWND) -> Result<HWND> {
    let ui = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() } as f32 / 96.0;
    let prefs = shared.borrow().prefs;
    let state = Editor {
        shared,
        main,
        current: None,
        rt: None,
        painter: None,
        res: None,
        thumbs: HashMap::new(),
        fmt_label: gfx::text_format_centered(10.5 * ui, false)?,
        fmt_small: gfx::text_format_centered(10.0 * ui, false)?,
        fmt_icon: gfx::text_format_centered(18.0 * ui, false)?,
        fmt_toast: gfx::text_format_centered(13.0 * ui, true)?,
        tool: prefs.tool,
        color_idx: prefs.color_idx,
        width_idx: prefs.width_idx,
        pen_cursors: HashMap::new(),
        drag: None,
        mouse: None,
        hover: None,
        view: View::default(),
        buttons: Vec::new(),
        empty_buttons: Vec::new(),
        recording: false,
        history_rects: Vec::new(),
        ui,
        toast: None,
        deferred: Vec::new(),
    };
    let wa = work_area_at_cursor();
    let (ww, wh) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
    let (w, h) = ((ww * 0.8) as i32, (wh * 0.8) as i32);
    let class = WindowClass::register::<Editor>("SniperEditor", IDC_ARROW, crate::app::app_icon(), HBRUSH::default());
    class.create(
        state,
        "Sniper",
        WINDOW_EX_STYLE::default(),
        WS_OVERLAPPEDWINDOW,
        wa.left + ((ww - w as f32) / 2.0) as i32,
        wa.top + ((wh - h as f32) / 2.0) as i32,
        w,
        h,
        None,
    )
}

fn rotate_about(deg: f32, cx: f32, cy: f32) -> Matrix3x2 {
    let (s, c) = deg.to_radians().sin_cos();
    Matrix3x2 { M11: c, M12: s, M21: -s, M22: c, M31: cx - cx * c + cy * s, M32: cy - cx * s - cy * c }
}

/// A 32x32 pen-shaped cursor with the hotspot at the tip; the tip is tinted with `tint`.
fn make_pen_cursor(tint: Color) -> HCURSOR {
    const N: i32 = 32;
    let (tip, end) = ((4.0f32, 27.5f32), (27.0f32, 4.5f32));
    let (ax, ay) = (end.0 - tip.0, end.1 - tip.1);
    let len = (ax * ax + ay * ay).sqrt();
    let (ux, uy) = (ax / len, ay / len);
    let tint = [(tint.2 * 255.0) as u8, (tint.1 * 255.0) as u8, (tint.0 * 255.0) as u8];
    let mut pixels = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let (px, py) = (x as f32 + 0.5 - tip.0, y as f32 + 0.5 - tip.1);
            let t = px * ux + py * uy;
            let d = (px * uy - py * ux).abs();
            let half = if t < 8.0 { 3.6 * (t / 8.0).max(0.0) } else { 3.6 };
            let inside = (half - d).min(t + 0.5).min(len - t);
            if inside <= -0.5 {
                continue;
            }
            let a = (inside + 0.5).clamp(0.0, 1.0);
            let outline = inside < 1.3 || (7.0..8.3).contains(&t);
            let rgb = if outline { [40, 40, 40] } else if t < 8.0 { tint } else { [245, 245, 245] };
            let o = ((y * N + x) * 4) as usize;
            for i in 0..3 {
                pixels[o + i] = (rgb[i] as f32 * a) as u8;
            }
            pixels[o + 3] = (a * 255.0) as u8;
        }
    }
    let mask = vec![0u8; (N * N / 8) as usize];
    unsafe {
        let color = CreateBitmap(N, N, 1, 32, Some(pixels.as_ptr() as *const _));
        let mask = CreateBitmap(N, N, 1, 1, Some(mask.as_ptr() as *const _));
        let info = ICONINFO { fIcon: false.into(), xHotspot: tip.0 as u32, yHotspot: tip.1 as u32, hbmMask: mask, hbmColor: color };
        let cursor = CreateIconIndirect(&info).map(|h| HCURSOR(h.0)).unwrap_or_default();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        cursor
    }
}

fn contains(r: &D2D_RECT_F, p: Pt) -> bool {

    p.0 >= r.left && p.0 < r.right && p.1 >= r.top && p.1 < r.bottom
}

impl Editor {
    fn toolbar_h(&self) -> f32 {
        56.0 * self.ui
    }
    fn history_h(&self) -> f32 {
        88.0 * self.ui
    }

    fn layout(&mut self, w: f32) {
        let s = self.ui;
        let top = 4.0 * s;
        let bh = self.toolbar_h() - 8.0 * s;
        let mut x = 6.0 * s;
        self.buttons.clear();
        let mut push = |id: ButtonId, width: f32, x: &mut f32| {
            self.buttons.push((id, rect(*x, top, *x + width, top + bh)));
            *x += width + 2.0 * s;
        };
        push(ButtonId::Capture, 72.0 * s, &mut x);
        push(ButtonId::Record, 54.0 * s, &mut x);
        push(ButtonId::Delay, 54.0 * s, &mut x);
        x += 10.0 * s;
        for t in [Tool::Pen, Tool::Highlighter, Tool::Eraser, Tool::Rect, Tool::Ellipse, Tool::Arrow, Tool::Mosaic] {
            push(ButtonId::Tool(t), 54.0 * s, &mut x);
        }
        x += 10.0 * s;
        for i in 0..COLORS.len() {
            push(ButtonId::Color(i), 28.0 * s, &mut x);
        }
        x += 10.0 * s;
        for i in 0..WIDTHS.len() {
            push(ButtonId::Width(i), 28.0 * s, &mut x);
        }
        x += 10.0 * s;
        push(ButtonId::Undo, 54.0 * s, &mut x);
        push(ButtonId::Redo, 54.0 * s, &mut x);
        x += 10.0 * s;
        push(ButtonId::Copy, 60.0 * s, &mut x);
        push(ButtonId::Save, 54.0 * s, &mut x);
        let _ = w;
    }

    fn to_image(&self, p: Pt) -> Pt {
        ((p.0 - self.view.ox) / self.view.scale, (p.1 - self.view.oy) / self.view.scale)
    }

    fn in_canvas(&self, p: Pt) -> bool {
        let c = self.view.canvas;
        p.0 >= c.0 && p.0 < c.2 && p.1 >= c.1 && p.1 < c.3
    }

    fn button_at(&self, p: Pt) -> Option<ButtonId> {
        self.buttons.iter().chain(self.empty_buttons.iter()).find(|(_, r)| contains(r, p)).map(|(id, _)| *id)
    }

    fn color(&self) -> Color {
        COLORS[self.color_idx]
    }
    fn width(&self) -> f32 {
        WIDTHS[self.width_idx]
    }
    fn pen_cursor(&mut self) -> HCURSOR {
        let idx = self.color_idx;
        *self.pen_cursors.entry(idx).or_insert_with(|| make_pen_cursor(COLORS[idx]))
    }

    fn show_toast(&mut self, hwnd: HWND, text: &str) {
        self.toast = Some(text.to_string());
        unsafe {
            SetTimer(Some(hwnd), TIMER_TOAST, 1500, None);
        }
        invalidate(hwnd);
    }

    // ---- actions ------------------------------------------------------------

    fn on_button(&mut self, hwnd: HWND, id: ButtonId) {
        match id {
            ButtonId::Tool(t) => self.tool = t,
            ButtonId::Color(i) => self.color_idx = i,
            ButtonId::Width(i) => self.width_idx = i,
            ButtonId::Undo => self.with_doc(|d| {
                d.undo();
            }),
            ButtonId::Redo => self.with_doc(|d| {
                d.redo();
            }),
            ButtonId::Copy => self.copy(hwnd),
            ButtonId::Save => self.save(hwnd),
            ButtonId::Capture => unsafe {
                let _ = PostMessageW(Some(self.main), WM_APP_CAPTURE, WPARAM(0), LPARAM(0));
            },
            ButtonId::Record => unsafe {
                let cmd = if self.recording { CMD_RECORD_STOP } else { CMD_RECORD };
                let _ = PostMessageW(Some(self.main), WM_COMMAND, WPARAM(cmd), LPARAM(0));
            },
            ButtonId::Delay => {
                let main = self.main;
                self.deferred.push(Deferred::Run(Box::new(move |hwnd| unsafe {
                    let Ok(menu) = CreatePopupMenu() else { return };
                    let _ = AppendMenuW(menu, MF_STRING, 2, w!("3 秒後にキャプチャ"));
                    let _ = AppendMenuW(menu, MF_STRING, 3, w!("5 秒後にキャプチャ"));
                    let _ = AppendMenuW(menu, MF_STRING, 4, w!("10 秒後にキャプチャ"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None).0;
                    let _ = DestroyMenu(menu);
                    let delay = match cmd {
                        2 => 3,
                        3 => 5,
                        4 => 10,
                        _ => return,
                    };
                    let _ = PostMessageW(Some(main), WM_APP_CAPTURE, WPARAM(delay), LPARAM(0));
                })));
            }
        }
        invalidate(hwnd);
    }

    fn with_doc(&mut self, f: impl FnOnce(&mut doc::Document)) {
        let Some(id) = self.current else { return };
        let shared = self.shared.clone();
        let mut s = shared.borrow_mut();
        if let Some(d) = s.doc_mut(id) {
            f(d);
        }
    }

    fn flatten_current(&self) -> Option<crate::image::Image> {
        let id = self.current?;
        let shared = self.shared.clone();
        let s = shared.borrow();
        let d = s.doc(id)?;
        match flatten(d) {
            Ok(img) => Some(img),
            Err(e) => {
                message_box(&format!("画像の合成に失敗しました: {e}"), "Sniper");
                None
            }
        }
    }

    fn copy(&mut self, hwnd: HWND) {
        let Some(img) = self.flatten_current() else { return };
        match img.copy_to_clipboard(hwnd) {
            Ok(()) => self.show_toast(hwnd, "クリップボードにコピーしました"),
            Err(e) => message_box(&format!("クリップボードへのコピーに失敗しました: {e}"), "Sniper"),
        }
    }

    fn save(&mut self, _hwnd: HWND) {
        let Some(img) = self.flatten_current() else { return };
        let Ok(bytes) = img.encode_png() else { return };
        let dir = {
            let s = self.shared.borrow();
            if s.settings.save_dir.is_empty() { dialog::pictures_dir() } else { Some(s.settings.save_dir.clone()) }
        };
        let name = doc::timestamp_filename();
        self.deferred.push(Deferred::Run(Box::new(move |hwnd| {
            if let Some(path) = dialog::save_png_dialog(hwnd, dir.as_deref(), &name) {
                match std::fs::write(&path, &bytes) {
                    Ok(()) => unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_APP_EDITOR_TOAST, WPARAM(0), LPARAM(0));
                    },
                    Err(e) => message_box(&format!("保存に失敗しました: {e}"), "Sniper"),
                }
            }
        })));
    }

    // ---- mouse --------------------------------------------------------------

    fn begin_drag(&mut self, hwnd: HWND, p: Pt) {
        let Some(id) = self.current else { return };
        let ip = self.to_image(p);
        let (color, width) = (self.color(), self.width());
        let drag = match self.tool {
            Tool::Pen => Drag::Draw(Annotation::new(Kind::Stroke(vec![ip]), color, width)),
            Tool::Highlighter => Drag::Draw(Annotation::new(Kind::Highlight(vec![ip]), color.with_alpha(HIGHLIGHT_ALPHA), width * HIGHLIGHT_SCALE)),
            Tool::Rect => Drag::Draw(Annotation::new(Kind::Rect(ip, ip), color, width)),
            Tool::Ellipse => Drag::Draw(Annotation::new(Kind::Ellipse(ip, ip), color, width)),
            Tool::Arrow => Drag::Draw(Annotation::new(Kind::Arrow(ip, ip), color, width)),
            Tool::Mosaic => {
                let shared = self.shared.clone();
                let s = shared.borrow();
                let Some(d) = s.doc(id) else { return };
                Drag::Draw(Annotation::new(Kind::Mosaic(ip, ip, d.block), color, 0.0))

            }
            Tool::Eraser => Drag::Erase,
        };
        self.drag = Some(drag);
        unsafe {
            SetCapture(hwnd);
        }
        self.update_drag(p);
    }

    fn eraser_radius(&self) -> f32 {
        8.0 * self.ui / self.view.scale.max(0.01)
    }

    fn update_drag(&mut self, p: Pt) {
        let ip = self.to_image(p);
        let min_step = 0.75 / self.view.scale.max(0.01);
        if self.current.is_none() {
            return;
        }
        match &mut self.drag {
            Some(Drag::Draw(a)) => match &mut a.kind {
                Kind::Stroke(pts) | Kind::Highlight(pts) => {
                    if pts.last().is_none_or(|l| doc::dist(*l, ip) >= min_step) {
                        pts.push(ip);
                    }
                }
                Kind::Rect(_, b) | Kind::Ellipse(_, b) | Kind::Arrow(_, b) | Kind::Mosaic(_, b, _) => *b = ip,
            },
            Some(Drag::Erase) => {
                let r = self.eraser_radius();
                self.with_doc(|d| {
                    if let Some(i) = d.hit_test(ip, r) {
                        d.remove_at(i);
                    }
                });
            }
            None => {}
        }
    }

    fn end_drag(&mut self) {
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some(Drag::Draw(a)) = self.drag.take()
            && a.is_meaningful() {
                self.with_doc(|d| d.add(a));
            }
    }

    // ---- painting -----------------------------------------------------------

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
            self.painter = Painter::new(&rt).ok();
            self.res = None;
            self.thumbs.clear();
            self.rt = Some(rt);
        }
        self.rt.clone()
    }

    fn paint(&mut self, hwnd: HWND) {
        let Some(rt) = self.ensure_target(hwnd) else { return };
        let Some(painter) = self.painter.clone() else { return };
        let (w, h) = client_size(hwnd);
        let (w, h) = (w as f32, h as f32);
        self.layout(w);
        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&gfx::identity());
            rt.Clear(Some(&BG.d2d()));
            self.paint_canvas(&rt, &painter, w, h);
            self.paint_toolbar(&rt, &painter, w);
            self.paint_history(&rt, &painter, w, h);
            if let Some(t) = self.toast.clone() {
                let tw = gfx::measure_text(&t, &self.fmt_toast) + 40.0 * self.ui;
                let th = 34.0 * self.ui;
                let x = (w - tw) / 2.0;
                let y = self.toolbar_h() + 16.0 * self.ui;
                let rr = D2D1_ROUNDED_RECT { rect: rect(x, y, x + tw, y + th), radiusX: 8.0, radiusY: 8.0 };
                painter.brush.SetColor(&Color(0.0, 0.0, 0.0, 0.8).d2d());
                rt.FillRoundedRectangle(&rr, &painter.brush);
                painter.brush.SetColor(&ICON.d2d());
                gfx::draw_text(&rt, &t, &self.fmt_toast, rr.rect, &painter.brush);
            }
            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                self.res = None;
                self.thumbs.clear();
            }
        }
    }

    fn paint_canvas(&mut self, rt: &ID2D1HwndRenderTarget, painter: &Painter, w: f32, h: f32) {
        let s = self.ui;
        let canvas = (0.0, self.toolbar_h(), w, h - self.history_h());
        self.view.canvas = canvas;
        let shared = self.shared.clone();
        let sh = shared.borrow();
        let doc = self.current.and_then(|id| sh.doc(id));
        let Some(doc) = doc else {
            drop(sh);
            self.paint_empty(rt, painter, canvas);
            return;
        };
        self.empty_buttons.clear();
        if self.res.as_ref().is_none_or(|r| r.doc_id != doc.id) {
            self.res = doc.decode_base().ok().and_then(|img| DocResources::new(rt, doc, &img).ok());
        }
        let Some(res) = &self.res else { return };
        let pad = 12.0 * s;
        let (cw, ch) = (canvas.2 - canvas.0 - pad * 2.0, canvas.3 - canvas.1 - pad * 2.0);
        let scale = (cw / doc.width as f32).min(ch / doc.height as f32).clamp(0.01, 1.0);
        let ox = canvas.0 + (canvas.2 - canvas.0 - doc.width as f32 * scale) / 2.0;
        let oy = canvas.1 + (canvas.3 - canvas.1 - doc.height as f32 * scale) / 2.0;
        self.view.scale = scale;
        self.view.ox = ox;
        self.view.oy = oy;
        let extra = match &self.drag {
            Some(Drag::Draw(a)) => Some(a),
            _ => None,
        };
        unsafe {
            rt.PushAxisAlignedClip(&rect(canvas.0, canvas.1, canvas.2, canvas.3), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTransform(&gfx::scale_translate(scale, ox, oy));
            painter.document(rt, res, doc, extra);
            rt.SetTransform(&gfx::identity());
            painter.brush.SetColor(&Color(0.0, 0.0, 0.0, 0.5).d2d());
            rt.DrawRectangle(&rect(ox - 0.5, oy - 0.5, ox + doc.width as f32 * scale + 0.5, oy + doc.height as f32 * scale + 0.5), &painter.brush, 1.0, None);
            if self.tool == Tool::Eraser
                && self.drag.is_none()
                && let Some(m) = self.mouse.filter(|m| self.in_canvas(*m)) {
                    painter.brush.SetColor(&Color(1.0, 1.0, 1.0, 0.9).d2d());
                    let e = D2D1_ELLIPSE { point: v2(m.0, m.1), radiusX: 8.0 * s, radiusY: 8.0 * s };
                    rt.DrawEllipse(&e, &painter.brush, 1.5, None);
                }
            // While a mosaic rectangle is being dragged, outline it so the area is visible on busy images.
            if let Some(Drag::Draw(Annotation { kind: Kind::Mosaic(p, q, _), .. })) = &self.drag {
                let (l, t, r, b) = doc::norm_rect(*p, *q);
                let o = rect(ox + l * scale, oy + t * scale, ox + r * scale, oy + b * scale);
                painter.brush.SetColor(&Color(0.0, 0.0, 0.0, 0.7).d2d());
                rt.DrawRectangle(&o, &painter.brush, 3.0, None);
                painter.brush.SetColor(&Color(1.0, 1.0, 1.0, 0.95).d2d());
                rt.DrawRectangle(&o, &painter.brush, 1.0, None);
            }

            rt.PopAxisAlignedClip();
        }
    }

    /// No capture yet: big start buttons in the middle of the canvas, like Snipping Tool.
    fn paint_empty(&mut self, rt: &ID2D1HwndRenderTarget, painter: &Painter, canvas: (f32, f32, f32, f32)) {
        let s = self.ui;
        let (hk, rhk) = {
            let sh = self.shared.borrow();
            (sh.settings.hotkey.clone(), sh.settings.record_hotkey.clone())
        };
        let (bw, bh, gap) = (190.0 * s, 56.0 * s, 14.0 * s);
        let cx = (canvas.0 + canvas.2) / 2.0;
        let cy = (canvas.1 + canvas.3) / 2.0 - 10.0 * s;
        let cap = rect(cx - bw - gap / 2.0, cy - bh / 2.0, cx - gap / 2.0, cy + bh / 2.0);
        let recb = rect(cx + gap / 2.0, cy - bh / 2.0, cx + gap / 2.0 + bw, cy + bh / 2.0);
        self.empty_buttons.clear();
        self.empty_buttons.push((ButtonId::Capture, cap));
        self.empty_buttons.push((ButtonId::Record, recb));
        let b = &painter.brush;
        unsafe {
            for (id, r) in &self.empty_buttons {
                let hover = self.hover == Some(*id);
                let fill = match id {
                    ButtonId::Capture => if hover { ACTIVE_HOVER } else { ACTIVE },
                    _ if self.recording => if hover { REC_ACTIVE_HOVER } else { REC_ACTIVE },
                    _ => if hover { BUTTON_HOVER } else { BUTTON },
                };
                b.SetColor(&fill.d2d());
                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: *r, radiusX: 8.0 * s, radiusY: 8.0 * s }, b);
                let my = (r.top + r.bottom) / 2.0;
                b.SetColor(&ICON.d2d());
                let text = match id {
                    ButtonId::Capture => {
                        self.icon_capture(rt, b, r.left + 30.0 * s, my);
                        "新規キャプチャ"
                    }
                    _ => {
                        self.icon_record(rt, b, r.left + 30.0 * s, my);
                        if self.recording { "録画を停止" } else { "録画を開始" }
                    }
                };
                gfx::draw_text(rt, text, &self.fmt_toast, rect(r.left + 44.0 * s, r.top, r.right, r.bottom), b);
            }
            b.SetColor(&MUTED.d2d());
            let hint = format!("{hk} キャプチャ  /  {rhk} 録画      閉じてもトレイに常駐します");
            gfx::draw_text(rt, &hint, &self.fmt_label, rect(canvas.0, cy + bh / 2.0 + 18.0 * s, canvas.2, cy + bh / 2.0 + 40.0 * s), b);
        }
    }

    /// Viewfinder: four corners and a dot.
    fn icon_capture(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
        let s = self.ui;
        let (l, t, r, bt) = (cx - 9.0 * s, cy - 8.0 * s, cx + 9.0 * s, cy + 8.0 * s);
        let k = 5.0 * s;
        let wdt = 2.0 * s;
        unsafe {
            for (x, y, dx, dy) in [(l, t, 1.0, 1.0), (r, t, -1.0, 1.0), (l, bt, 1.0, -1.0), (r, bt, -1.0, -1.0)] {
                rt.DrawLine(v2(x, y), v2(x + dx * k, y), b, wdt, None);
                rt.DrawLine(v2(x, y), v2(x, y + dy * k), b, wdt, None);
            }
            rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 3.0 * s, radiusY: 3.0 * s }, b);
        }
    }

    /// Red dot, or a white stop square while recording. Leaves the brush white.
    fn icon_record(&self, rt: &ID2D1HwndRenderTarget, b: &ID2D1SolidColorBrush, cx: f32, cy: f32) {
        let s = self.ui;
        unsafe {
            if self.recording {
                let r = rect(cx - 6.5 * s, cy - 6.5 * s, cx + 6.5 * s, cy + 6.5 * s);
                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 2.0 * s, radiusY: 2.0 * s }, b);
            } else {
                b.SetColor(&REC.d2d());
                rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 7.0 * s, radiusY: 7.0 * s }, b);
                b.SetColor(&ICON.d2d());
            }
        }
    }

    fn paint_toolbar(&self, rt: &ID2D1HwndRenderTarget, painter: &Painter, w: f32) {
        let s = self.ui;
        let (can_undo, can_redo) = {
            let sh = self.shared.borrow();
            match self.current.and_then(|id| sh.doc(id)) {
                Some(d) => (d.can_undo(), d.can_redo()),
                None => (false, false),
            }
        };
        unsafe {
            painter.brush.SetColor(&BAR.d2d());
            rt.FillRectangle(&rect(0.0, 0.0, w, self.toolbar_h()), &painter.brush);
            for (id, r) in &self.buttons {
                let active = matches!(id, ButtonId::Tool(t) if *t == self.tool);
                let rec_on = *id == ButtonId::Record && self.recording;
                let enabled = match id {
                    ButtonId::Undo => can_undo,
                    ButtonId::Redo => can_redo,
                    _ => true,
                };
                if active || rec_on || (self.hover == Some(*id) && enabled) {
                    let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 6.0 * s, radiusY: 6.0 * s };
                    let hover = self.hover == Some(*id);
                    let fill = if rec_on {
                        if hover { REC_ACTIVE_HOVER } else { REC_ACTIVE }
                    } else if active {
                        ACTIVE
                    } else {
                        HOVER
                    };
                    painter.brush.SetColor(&fill.d2d());
                    rt.FillRoundedRectangle(&rr, &painter.brush);
                }
                let (cx, cy) = ((r.left + r.right) / 2.0, r.top + 18.0 * s);
                let icon_color = if enabled { ICON } else { ICON.with_alpha(0.3) };
                painter.brush.SetColor(&icon_color.d2d());
                let label = self.draw_icon(rt, painter, *id, cx, cy);
                if let Some(label) = label {
                    painter.brush.SetColor(&if enabled { ICON } else { MUTED }.d2d());
                    gfx::draw_text(rt, label, &self.fmt_label, rect(r.left - 4.0, r.bottom - 18.0 * s, r.right + 4.0, r.bottom), &painter.brush);
                }
            }
        }
    }

    /// Draw the icon of a toolbar button and return its label.
    fn draw_icon(&self, rt: &ID2D1HwndRenderTarget, painter: &Painter, id: ButtonId, cx: f32, cy: f32) -> Option<&'static str> {
        let s = self.ui;
        let b = &painter.brush;
        let st = &painter.style;
        unsafe {
            match id {
                ButtonId::Tool(Tool::Pen) => {
                    rt.DrawLine(v2(cx - 7.0 * s, cy + 7.0 * s), v2(cx + 7.0 * s, cy - 7.0 * s), b, 3.5 * s, st);
                    Some("ペン")
                }
                ButtonId::Tool(Tool::Highlighter) => {
                    // Translucent wide slash with flat ends, like the mark it makes.
                    b.SetColor(&ICON.with_alpha(0.55).d2d());
                    rt.DrawLine(v2(cx - 6.0 * s, cy + 6.0 * s), v2(cx + 6.0 * s, cy - 6.0 * s), b, 8.0 * s, &painter.flat);
                    b.SetColor(&ICON.d2d());
                    rt.DrawLine(v2(cx - 9.0 * s, cy + 9.0 * s), v2(cx - 6.0 * s, cy + 6.0 * s), b, 2.0 * s, st);
                    Some("蛍光ペン")
                }
                ButtonId::Tool(Tool::Eraser) => {
                    rt.SetTransform(&rotate_about(-45.0, cx, cy));
                    let rr = D2D1_ROUNDED_RECT { rect: rect(cx - 9.0 * s, cy - 5.0 * s, cx + 9.0 * s, cy + 5.0 * s), radiusX: 2.0 * s, radiusY: 2.0 * s };
                    rt.DrawRoundedRectangle(&rr, b, 1.8 * s, None);
                    rt.DrawLine(v2(cx - 2.0 * s, cy - 5.0 * s), v2(cx - 2.0 * s, cy + 5.0 * s), b, 1.8 * s, None);
                    rt.SetTransform(&gfx::identity());
                    Some("消しゴム")
                }
                ButtonId::Tool(Tool::Rect) => {
                    rt.DrawRectangle(&rect(cx - 9.0 * s, cy - 6.0 * s, cx + 9.0 * s, cy + 6.0 * s), b, 2.0 * s, None);
                    Some("矩形")
                }
                ButtonId::Tool(Tool::Ellipse) => {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 9.0 * s, radiusY: 6.5 * s }, b, 2.0 * s, None);
                    Some("楕円")
                }
                ButtonId::Tool(Tool::Arrow) => {
                    rt.DrawLine(v2(cx - 8.0 * s, cy + 7.0 * s), v2(cx + 8.0 * s, cy - 7.0 * s), b, 2.0 * s, st);
                    rt.DrawLine(v2(cx + 8.0 * s, cy - 7.0 * s), v2(cx + 1.0 * s, cy - 7.0 * s), b, 2.0 * s, st);
                    rt.DrawLine(v2(cx + 8.0 * s, cy - 7.0 * s), v2(cx + 8.0 * s, cy), b, 2.0 * s, st);
                    Some("矢印")
                }
                ButtonId::Tool(Tool::Mosaic) => {
                    let c = 5.5 * s;
                    for j in 0..3 {
                        for i in 0..3 {
                            if (i + j) % 2 == 0 {
                                let x = cx - 1.5 * c + i as f32 * c;
                                let y = cy - 1.5 * c + j as f32 * c;
                                rt.FillRectangle(&rect(x, y, x + c, y + c), b);
                            }
                        }
                    }
                    Some("モザイク")
                }
                ButtonId::Color(i) => {
                    let col = COLORS[i];
                    let cy = cy + 6.0 * s;
                    let e = D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 9.0 * s, radiusY: 9.0 * s };
                    b.SetColor(&col.d2d());
                    rt.FillEllipse(&e, b);
                    b.SetColor(&Color::rgb(90, 90, 90).d2d());
                    rt.DrawEllipse(&e, b, 1.0, None);
                    if i == self.color_idx {
                        b.SetColor(&ICON.d2d());
                        let ring = D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 12.0 * s, radiusY: 12.0 * s };
                        rt.DrawEllipse(&ring, b, 2.0 * s, None);
                    }
                    None
                }
                ButtonId::Width(i) => {
                    let cy = cy + 6.0 * s;
                    let r = [2.0, 4.0, 6.5][i] * s;
                    b.SetColor(&self.color().d2d());
                    rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, b);
                    b.SetColor(&Color::rgb(90, 90, 90).d2d());
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, b, 1.0, None);
                    if i == self.width_idx {
                        b.SetColor(&ICON.d2d());
                        rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: 12.0 * s, radiusY: 12.0 * s }, b, 2.0 * s, None);
                    }
                    None
                }
                ButtonId::Undo => {
                    gfx::draw_text(rt, "↶", &self.fmt_icon, rect(cx - 20.0, cy - 14.0 * s, cx + 20.0, cy + 14.0 * s), b);
                    Some("元に戻す")
                }
                ButtonId::Redo => {
                    gfx::draw_text(rt, "↷", &self.fmt_icon, rect(cx - 20.0, cy - 14.0 * s, cx + 20.0, cy + 14.0 * s), b);
                    Some("やり直す")
                }
                ButtonId::Copy => {
                    rt.DrawRectangle(&rect(cx - 8.0 * s, cy - 8.0 * s, cx + 3.0 * s, cy + 3.0 * s), b, 1.8 * s, None);
                    rt.DrawRectangle(&rect(cx - 3.0 * s, cy - 3.0 * s, cx + 8.0 * s, cy + 8.0 * s), b, 1.8 * s, None);
                    Some("コピー")
                }
                ButtonId::Save => {
                    rt.DrawRectangle(&rect(cx - 8.0 * s, cy - 8.0 * s, cx + 8.0 * s, cy + 8.0 * s), b, 1.8 * s, None);
                    rt.FillRectangle(&rect(cx - 4.0 * s, cy - 8.0 * s, cx + 4.0 * s, cy - 2.0 * s), b);
                    rt.DrawRectangle(&rect(cx - 5.0 * s, cy + 2.0 * s, cx + 5.0 * s, cy + 8.0 * s), b, 1.5 * s, None);
                    Some("保存")
                }
                ButtonId::Capture => {
                    self.icon_capture(rt, b, cx, cy);
                    Some("新規キャプチャ")
                }
                ButtonId::Record => {
                    self.icon_record(rt, b, cx, cy);
                    Some(if self.recording { "停止" } else { "録画" })
                }
                ButtonId::Delay => {
                    // Little alarm clock, matching the countdown window.
                    let r = 7.5 * s;
                    let cy = cy + 1.5 * s;
                    for sx in [-1.0, 1.0] {
                        rt.FillEllipse(&D2D1_ELLIPSE { point: v2(cx + sx * 5.5 * s, cy - 7.0 * s), radiusX: 2.4 * s, radiusY: 2.4 * s }, b);
                        rt.DrawLine(v2(cx + sx * 3.5 * s, cy + 6.5 * s), v2(cx + sx * 5.5 * s, cy + 9.5 * s), b, 2.0 * s, st);
                    }
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, b, 2.0 * s, None);
                    rt.DrawLine(v2(cx, cy), v2(cx, cy - 4.5 * s), b, 2.0 * s, st);
                    rt.DrawLine(v2(cx, cy), v2(cx + 3.5 * s, cy + 2.0 * s), b, 2.0 * s, st);
                    Some("遅延")
                }
            }
        }
    }

    fn paint_history(&mut self, rt: &ID2D1HwndRenderTarget, painter: &Painter, w: f32, h: f32) {
        let s = self.ui;
        let top = h - self.history_h();
        let shared = self.shared.clone();
        let sh = shared.borrow();
        self.history_rects.clear();
        unsafe {
            painter.brush.SetColor(&BAR.d2d());
            rt.FillRectangle(&rect(0.0, top, w, h), &painter.brush);
            painter.brush.SetColor(&MUTED.d2d());
            gfx::draw_text(rt, "履歴", &self.fmt_small, rect(0.0, top + 2.0 * s, 40.0 * s, top + 16.0 * s), &painter.brush);
            let (tw, th) = (108.0 * s, 60.0 * s);
            let mut x = 10.0 * s;
            let y = top + 8.0 * s;
            for d in sh.history.iter() {
                if x + tw > w {
                    break;
                }
                let r = rect(x, y, x + tw, y + th);
                self.history_rects.push((d.id, r));
                painter.brush.SetColor(&Color::rgb(20, 20, 20).d2d());
                rt.FillRectangle(&r, &painter.brush);
                if !self.thumbs.contains_key(&d.id)
                    && let Ok(bmp) = gfx::bitmap_from_image(rt, &d.thumb) {
                        self.thumbs.insert(d.id, bmp);
                    }
                if let Some(bmp) = self.thumbs.get(&d.id) {
                    let (iw, ih) = (d.thumb.width as f32, d.thumb.height as f32);
                    let sc = (tw / iw).min(th / ih);
                    let (dw, dh) = (iw * sc, ih * sc);
                    let dst = rect(x + (tw - dw) / 2.0, y + (th - dh) / 2.0, x + (tw + dw) / 2.0, y + (th + dh) / 2.0);
                    rt.DrawBitmap(bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                let selected = self.current == Some(d.id);
                painter.brush.SetColor(&if selected { ACCENT } else { Color::rgb(70, 70, 70) }.d2d());
                rt.DrawRectangle(&rect(r.left - 1.0, r.top - 1.0, r.right + 1.0, r.bottom + 1.0), &painter.brush, if selected { 2.0 * s } else { 1.0 }, None);
                painter.brush.SetColor(&if selected { ICON } else { MUTED }.d2d());
                gfx::draw_text(rt, &d.label(), &self.fmt_small, rect(x - 10.0, y + th + 1.0 * s, x + tw + 10.0, y + th + 16.0 * s), &painter.brush);
                x += tw + 10.0 * s;
            }
        }
    }

    // ---- keyboard -----------------------------------------------------------

    fn key(&mut self, hwnd: HWND, vk: u16) {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let vk = VIRTUAL_KEY(vk);
        if ctrl {
            match vk {
                VK_Z if shift => self.on_button(hwnd, ButtonId::Redo),
                VK_Z => self.on_button(hwnd, ButtonId::Undo),
                VK_Y => self.on_button(hwnd, ButtonId::Redo),
                VK_C => self.on_button(hwnd, ButtonId::Copy),
                VK_S => self.on_button(hwnd, ButtonId::Save),
                VK_N => self.on_button(hwnd, ButtonId::Capture),
                VK_R => self.on_button(hwnd, ButtonId::Record),
                _ => {}
            }
            return;
        }
        if vk == VK_RETURN && self.current.is_none() {
            self.on_button(hwnd, ButtonId::Capture);
            return;
        }
        let tool = match vk {
            VK_P => Some(Tool::Pen),
            VK_H => Some(Tool::Highlighter),
            VK_E => Some(Tool::Eraser),
            VK_R => Some(Tool::Rect),
            VK_O => Some(Tool::Ellipse),
            VK_A => Some(Tool::Arrow),
            VK_M => Some(Tool::Mosaic),
            _ => None,
        };
        if let Some(t) = tool {
            self.tool = t;
            invalidate(hwnd);
        } else if vk == VK_ESCAPE {
            self.deferred.push(Deferred::Close);
        } else if (VK_1.0..=VK_6.0).contains(&vk.0) {
            self.color_idx = (vk.0 - VK_1.0) as usize;
            invalidate(hwnd);
        }
    }
}

impl Window for Editor {
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.ui = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
                Some(LRESULT(0))
            }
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
            WM_SIZE => {
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = lp.0 as *mut MINMAXINFO;
                unsafe {
                    (*mmi).ptMinTrackSize = POINT { x: (1190.0 * self.ui) as i32, y: (520.0 * self.ui) as i32 };
                }
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                self.ui = hiword(wp.0) as f32 / 96.0;
                if let (Ok(a), Ok(b), Ok(c), Ok(d)) = (
                    gfx::text_format_centered(10.5 * self.ui, false),
                    gfx::text_format_centered(10.0 * self.ui, false),
                    gfx::text_format_centered(18.0 * self.ui, false),
                    gfx::text_format_centered(13.0 * self.ui, true),
                ) {
                    self.fmt_label = a;
                    self.fmt_small = b;
                    self.fmt_icon = c;
                    self.fmt_toast = d;
                }
                let r = unsafe { *(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR if loword(lp.0 as usize) as u32 == HTCLIENT => {
                let on_canvas = self.mouse.is_some_and(|m| self.in_canvas(m)) && self.current.is_some();
                let on_start_button = self.current.is_none() && self.hover.is_some();
                let cursor = match self.tool {
                    _ if on_start_button => unsafe { LoadCursorW(None, IDC_HAND).ok() },
                    _ if !on_canvas => unsafe { LoadCursorW(None, IDC_ARROW).ok() },
                    Tool::Pen => Some(self.pen_cursor()),
                    _ => unsafe { LoadCursorW(None, IDC_CROSS).ok() },
                };
                unsafe {
                    SetCursor(cursor);
                }

                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lp);
                let p = (x as f32, y as f32);
                if let Some(id) = self.button_at(p) {
                    self.on_button(hwnd, id);
                } else if let Some((id, _)) = self.history_rects.iter().find(|(_, r)| contains(r, p)) {
                    self.current = Some(*id);
                    self.drag = None;
                    invalidate(hwnd);
                } else if self.in_canvas(p) {
                    self.begin_drag(hwnd, p);
                    invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lp);
                let p = (x as f32, y as f32);
                self.mouse = Some(p);
                if self.drag.is_some() {
                    self.update_drag(p);
                    invalidate(hwnd);
                } else {
                    let hover = self.button_at(p);
                    if hover != self.hover {
                        self.hover = hover;
                        invalidate(hwnd);
                    }
                    if self.tool == Tool::Eraser && self.in_canvas(p) {
                        invalidate(hwnd);
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.drag.is_some() {
                    let (x, y) = lparam_xy(lp);
                    self.update_drag((x as f32, y as f32));
                    self.end_drag();
                    invalidate(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                self.key(hwnd, wp.0 as u16);
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == TIMER_TOAST => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_TOAST);
                }
                self.toast = None;
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_EDITOR_TOAST => {
                self.show_toast(hwnd, "保存しました");
                Some(LRESULT(0))
            }
            WM_APP_RECORD_STATE => {
                self.recording = wp.0 != 0;
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_DOC_CHANGED => {
                self.current = self.shared.borrow().history.front().map(|d| d.id);
                self.drag = None;
                invalidate(hwnd);
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                // Destroy rather than hide: the window owns the Direct2D target and bitmaps,
                // and the app releases the whole graphics stack once it is gone.
                self.deferred.push(Deferred::Close);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.shared.borrow_mut().prefs = EditorPrefs { tool: self.tool, color_idx: self.color_idx, width_idx: self.width_idx };
                unsafe {
                    let _ = PostMessageW(Some(self.main), WM_APP_EDITOR_CLOSED, WPARAM(0), LPARAM(0));
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn deferred(&mut self) -> Vec<Deferred> {
        std::mem::take(&mut self.deferred)
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        for (_, c) in self.pen_cursors.drain() {
            unsafe {
                let _ = DestroyIcon(HICON(c.0));
            }
        }
    }
}
