//! Screen recording: grabs a region with GDI on a worker thread and feeds it to the MP4 writer,
//! while the UI thread shows a red frame around the region and a small bar with the elapsed
//! time and a stop button.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::gfx::{self, Color};
use crate::video::Mp4Writer;
use crate::win::*;

/// Posted to the main window when the stop button (or stop hotkey/menu) is used.
pub const WM_APP_RECORD_STOP: u32 = WM_APP + 30;
/// Posted by the worker thread once the file is finalized (or recording failed).
pub const WM_APP_RECORD_DONE: u32 = WM_APP + 31;

#[derive(Clone, Copy, Debug)]
pub struct RecordOptions {
    pub fps: u32,
    pub max_secs: u32,
    pub cursor: bool,
}

pub struct RecordResult {
    pub path: String,
    pub frames: u32,
    pub seconds: f32,
}

pub struct Recorder {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<std::result::Result<RecordResult, String>>>,
    border: HWND,
    bar: HWND,
}

impl Recorder {
    /// Start recording `rect` (physical screen pixels) to `path`. `main` receives
    /// `WM_APP_RECORD_DONE` when the worker finishes.
    pub fn start(rect: RECT, path: String, opts: RecordOptions, main: HWND) -> Result<Recorder> {
        // H.264 needs even dimensions.
        let w = ((rect.right - rect.left) & !1).max(2);
        let h = ((rect.bottom - rect.top) & !1).max(2);
        let rect = RECT { left: rect.left, top: rect.top, right: rect.left + w, bottom: rect.top + h };
        let stop = Arc::new(AtomicBool::new(false));
        let start = Instant::now();
        let border = show_border(rect)?;
        let bar = show_bar(rect, start, main)?;
        let thread = {
            let stop = stop.clone();
            let path = path.clone();
            let main = main.0 as isize;
            std::thread::Builder::new()
                .name("sniper-record".into())
                .spawn(move || {
                    let r = record_loop(rect, &path, opts, &stop, start);
                    unsafe {
                        let _ = PostMessageW(Some(HWND(main as *mut _)), WM_APP_RECORD_DONE, WPARAM(0), LPARAM(0));
                    }
                    r
                })
                .map_err(|e| err(&format!("thread: {e}")))?
        };
        Ok(Recorder { stop, thread: Some(thread), border, bar })
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Stop (if still running), wait for the file to be finalized and tear down the UI.
    pub fn finish(mut self) -> std::result::Result<RecordResult, String> {
        self.request_stop();
        let r = self.thread.take().map_or(Err("no recording thread".to_string()), |t| t.join().unwrap_or_else(|_| Err("recording thread panicked".into())));
        self.close_windows();
        r
    }

    fn close_windows(&mut self) {
        unsafe {
            for h in [self.bar, self.border] {
                if !h.is_invalid() {
                    let _ = DestroyWindow(h);
                }
            }
        }
        self.bar = HWND::default();
        self.border = HWND::default();
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.close_windows();
    }
}

fn record_loop(rect: RECT, path: &str, opts: RecordOptions, stop: &AtomicBool, start: Instant) -> std::result::Result<RecordResult, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let r = (|| -> Result<RecordResult> {
        let (w, h) = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
        let fps = opts.fps.clamp(5, 60);
        let mut grabber = FrameGrabber::new(rect)?;
        let mut writer = Mp4Writer::create(path, w, h, fps)?;
        let interval = Duration::from_secs_f64(1.0 / fps as f64);
        let max = Duration::from_secs(opts.max_secs.max(1) as u64);
        let mut next = start;
        let mut frames = 0u32;
        while !stop.load(Ordering::SeqCst) {
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
            }
            let ts = start.elapsed();
            if ts >= max {
                break;
            }
            let pixels = grabber.grab(opts.cursor)?;
            writer.write_frame(pixels, ts)?;
            frames += 1;
            next += interval;
            if next + interval < Instant::now() {
                next = Instant::now();
            }
        }
        let seconds = start.elapsed().as_secs_f32();
        writer.finish()?;
        Ok(RecordResult { path: path.to_string(), frames, seconds })
    })()
    .map_err(|e| e.to_string());
    unsafe {
        CoUninitialize();
    }
    r
}

/// Reusable GDI capture of one screen rectangle into a bottom-up 32-bit DIB.
struct FrameGrabber {
    rect: RECT,
    screen: HDC,
    mem: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}

impl FrameGrabber {
    fn new(rect: RECT) -> Result<Self> {
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err(err("GetDC"));
            }
            let mem = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: h, // bottom-up, which is what Media Foundation expects for RGB32
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let dib = match CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(d) => d,
                Err(e) => {
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    return Err(e);
                }
            };
            let old = SelectObject(mem, HGDIOBJ(dib.0));
            Ok(FrameGrabber { rect, screen, mem, dib, old, bits: bits as *mut u8, len: (w * h * 4) as usize })
        }
    }

    fn grab(&mut self, with_cursor: bool) -> Result<&[u8]> {
        let (w, h) = (self.rect.right - self.rect.left, self.rect.bottom - self.rect.top);
        unsafe {
            BitBlt(self.mem, 0, 0, w, h, Some(self.screen), self.rect.left, self.rect.top, SRCCOPY)?;
            if with_cursor {
                let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
                if GetCursorInfo(&mut ci).is_ok() && ci.flags == CURSOR_SHOWING && !ci.hCursor.is_invalid() {
                    let mut ii = ICONINFO::default();
                    let (hx, hy) = if GetIconInfo(HICON(ci.hCursor.0), &mut ii).is_ok() {
                        let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
                        let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
                        (ii.xHotspot as i32, ii.yHotspot as i32)
                    } else {
                        (0, 0)
                    };
                    let _ = DrawIconEx(self.mem, ci.ptScreenPos.x - self.rect.left - hx, ci.ptScreenPos.y - self.rect.top - hy, HICON(ci.hCursor.0), 0, 0, 0, None, DI_NORMAL);
                }
            }
            let _ = GdiFlush();
            Ok(std::slice::from_raw_parts(self.bits, self.len))
        }
    }
}

impl Drop for FrameGrabber {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(HGDIOBJ(self.dib.0));
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}

// ---- Border window -----------------------------------------------------------------------------

const BORDER: i32 = 4;

struct Border;

impl Window for Border {
    fn message(&mut self, _hwnd: HWND, _msg: u32, _wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        None
    }
}

/// Red frame just outside the recorded region; click-through and excluded from capture.
fn show_border(rect: RECT) -> Result<HWND> {
    let (w, h) = (rect.right - rect.left + BORDER * 2, rect.bottom - rect.top + BORDER * 2);
    let class = WindowClass::register::<Border>("SniperRecordBorder", IDC_ARROW, HICON::default(), HBRUSH::default());
    let hwnd = class.create(
        Border,
        "Sniper",
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
        WS_POPUP,
        rect.left - BORDER,
        rect.top - BORDER,
        w,
        h,
        None,
    )?;
    let (wu, hu) = (w as usize, h as usize);
    let mut px = vec![0u8; wu * hu * 4];
    for y in 0..hu {
        for x in 0..wu {
            let d = x.min(y).min(wu - 1 - x).min(hu - 1 - y);
            if d < BORDER as usize {
                let o = (y * wu + x) * 4;
                // Dark outermost and innermost pixel rows, red band in between (premultiplied BGRA).
                let c: [u8; 4] = if d == 0 || d == BORDER as usize - 1 { [20, 20, 40, 255] } else { [48, 48, 235, 255] };
                px[o..o + 4].copy_from_slice(&c);
            }
        }
    }
    gfx::update_layered_pixels(hwnd, &px, wu * 4, w as u32, h as u32)?;
    unsafe {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    Ok(hwnd)
}

// ---- Control bar -------------------------------------------------------------------------------

const BAR_W: f32 = 168.0;
const BAR_H: f32 = 36.0;
const TIMER_TICK: usize = 1;

struct Bar {
    main: HWND,
    start: Instant,
    scale: f32,
    blink: bool,
    hover: bool,
    fmt: IDWriteTextFormat,
}

fn show_bar(rect: RECT, start: Instant, main: HWND) -> Result<HWND> {
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (w, h) = ((BAR_W * scale) as i32, (BAR_H * scale) as i32);
    let gap = (8.0 * scale) as i32;
    // Above the region when there is room, else below, else inside the top-right corner.
    let mon = monitor_work_area(rect);
    let x = (rect.right - w).max(mon.left).min(mon.right - w);
    let y = if rect.top - BORDER - gap - h >= mon.top {
        rect.top - BORDER - gap - h
    } else if rect.bottom + BORDER + gap + h <= mon.bottom {
        rect.bottom + BORDER + gap
    } else {
        rect.top + gap
    };
    let state = Bar { main, start, scale, blink: true, hover: false, fmt: gfx::text_format(13.0 * scale, true)? };
    let class = WindowClass::register::<Bar>("SniperRecordBar", IDC_ARROW, HICON::default(), HBRUSH::default());
    let hwnd = class.create(state, "Sniper", WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED, WS_POPUP, x, y, w, h, None)?;
    unsafe {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_TICK, 500, None);
        let _ = PostMessageW(Some(hwnd), WM_TIMER, WPARAM(TIMER_TICK), LPARAM(0));
    }
    Ok(hwnd)
}

fn monitor_work_area(rect: RECT) -> RECT {
    unsafe {
        let hm = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(hm, &mut mi).as_bool() { mi.rcWork } else { virtual_screen() }
    }
}

impl Bar {
    fn stop_rect(&self) -> (f32, f32, f32, f32) {
        let s = self.scale;
        (BAR_W * s - 72.0 * s, 5.0 * s, BAR_W * s - 6.0 * s, BAR_H * s - 5.0 * s)
    }

    fn render(&self, hwnd: HWND) {
        let (w, h) = client_size(hwnd);
        let Ok((bmp, rt)) = gfx::create_wic_target(w, h) else { return };
        let s = self.scale;
        let (wf, hf) = (w as f32, h as f32);
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&Color(0.0, 0.0, 0.0, 0.0).d2d()));
            if let Ok(brush) = gfx::solid_brush(&rt, Color::rgb(30, 30, 34)) {
                let pill = D2D1_ROUNDED_RECT { rect: gfx::rect(0.0, 0.0, wf, hf), radiusX: hf / 2.0, radiusY: hf / 2.0 };
                brush.SetColor(&Color(0.12, 0.12, 0.13, 0.94).d2d());
                rt.FillRoundedRectangle(&pill, &brush);
                // Blinking red dot and elapsed time.
                brush.SetColor(&if self.blink { Color::rgb(235, 60, 60) } else { Color::rgb(120, 40, 40) }.d2d());
                rt.FillEllipse(&D2D1_ELLIPSE { point: gfx::v2(16.0 * s, hf / 2.0), radiusX: 5.0 * s, radiusY: 5.0 * s }, &brush);
                let secs = self.start.elapsed().as_secs();
                brush.SetColor(&Color::rgb(245, 245, 245).d2d());
                gfx::draw_text(&rt, &format!("{:02}:{:02}", secs / 60, secs % 60), &self.fmt, gfx::rect(28.0 * s, 0.0, 100.0 * s, hf), &brush);
                // Stop button.
                let (l, t, r, b) = self.stop_rect();
                let btn = D2D1_ROUNDED_RECT { rect: gfx::rect(l, t, r, b), radiusX: (b - t) / 2.0, radiusY: (b - t) / 2.0 };
                brush.SetColor(&if self.hover { Color::rgb(235, 60, 60) } else { Color::rgb(200, 48, 48) }.d2d());
                rt.FillRoundedRectangle(&btn, &brush);
                brush.SetColor(&Color::rgb(255, 255, 255).d2d());
                let sq = 4.5 * s;
                let (cx, cy) = (l + 14.0 * s, (t + b) / 2.0);
                rt.FillRectangle(&gfx::rect(cx - sq, cy - sq, cx + sq, cy + sq), &brush);
                gfx::draw_text(&rt, "停止", &self.fmt, gfx::rect(cx + 10.0 * s, t, r, b), &brush);
            }
            if rt.EndDraw(None, None).is_err() {
                return;
            }
        }
        let _ = gfx::update_layered_window(hwnd, &bmp, w, h);
    }

    fn in_stop(&self, lp: LPARAM) -> bool {
        let (x, y) = lparam_xy(lp);
        let (l, t, r, b) = self.stop_rect();
        (x as f32) >= l && (x as f32) <= r && (y as f32) >= t && (y as f32) <= b
    }
}

impl Window for Bar {
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_TIMER if wp.0 == TIMER_TICK => {
                self.blink = !self.blink;
                self.render(hwnd);
                Some(LRESULT(0))
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
                self.render(hwnd);
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_MOUSEMOVE => {
                let hover = self.in_stop(lp);
                if hover != self.hover {
                    self.hover = hover;
                    self.render(hwnd);
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let hand = self.in_stop(LPARAM(((pt.y as isize) << 16) | (pt.x as isize & 0xffff)));
                    SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok());
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                if self.in_stop(lp) {
                    unsafe {
                        let _ = PostMessageW(Some(self.main), WM_APP_RECORD_STOP, WPARAM(0), LPARAM(0));
                    }
                }
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_TICK);
                }
                None
            }
            _ => None,
        }
    }
}
