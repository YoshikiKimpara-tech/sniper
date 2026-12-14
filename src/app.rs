//! Hidden main window: tray icon, global hotkeys, the launcher window, delayed capture
//! orchestration, screen recording and the capture history shared with the editor.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::capture;
use crate::gfx;
use crate::countdown::{WM_APP_COUNTDOWN_SET, show_countdown};
use crate::dialog;
use crate::doc::Document;
use crate::editor::{EditorPrefs, create_editor};
use crate::launcher::{self, WM_APP_LAUNCHER_STATE};
use crate::overlay::{OverlayMode, show_overlay};
use crate::record::{RecordOptions, Recorder, WM_APP_RECORD_DONE, WM_APP_RECORD_STOP};
use crate::render::flatten;
use crate::settings::{Hotkey, Settings, parse_hotkey};
use crate::win::*;

/// Debug aid (`--instance NAME`): run beside another copy with its own window class and mutex and
/// without global hotkeys, so UI tests do not disturb the user's tray instance.
static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_instance(name: &str) {
    let _ = INSTANCE.set(name.to_string());
}

pub fn instance() -> Option<&'static str> {
    INSTANCE.get().map(String::as_str)
}

/// Class name of the hidden main window (suffixed for a named instance).
pub fn main_class() -> String {
    match instance() {
        Some(n) => format!("SniperMain.{n}"),
        None => "SniperMain".into(),
    }
}

/// wparam = delay in seconds.
pub const WM_APP_CAPTURE: u32 = WM_APP + 1;
/// lparam = `Box<Document>` raw pointer handed over by the overlay.
pub const WM_APP_CAPTURED: u32 = WM_APP + 2;
pub const WM_APP_CANCELLED: u32 = WM_APP + 3;
/// Sent to the editor when the newest history entry should be shown.
pub const WM_APP_DOC_CHANGED: u32 = WM_APP + 4;
const WM_APP_TRAY: u32 = WM_APP + 5;
/// Posted by the editor when its window is destroyed, so graphics resources can be released.
pub const WM_APP_EDITOR_CLOSED: u32 = WM_APP + 6;
/// lparam = `Box<RECT>` (screen pixels) chosen in the overlay for a recording.
pub const WM_APP_RECORD_REGION: u32 = WM_APP + 7;
/// Show (and raise) the launcher window; posted by a second instance started without arguments.
pub const WM_APP_SHOW_LAUNCHER: u32 = WM_APP + 8;
/// The launcher hid itself (close button / Esc).
pub const WM_APP_LAUNCHER_HIDDEN: u32 = WM_APP + 9;

const TIMER_COUNTDOWN: usize = 1;
const TIMER_CAPTURE: usize = 2;
const TIMER_RECORD_START: usize = 3;
/// Delay between hiding our windows and freezing the screen.
const HIDE_SETTLE_MS: u32 = 100;
const HOTKEY_ID: i32 = 1;
const HOTKEY_RECORD_ID: i32 = 2;
const TRAY_ID: u32 = 1;

const CMD_CAPTURE_NOW: usize = 1001;
const CMD_CAPTURE_3: usize = 1002;
const CMD_CAPTURE_5: usize = 1003;
pub const CMD_RECORD: usize = 1004;
pub const CMD_RECORD_STOP: usize = 1005;
const CMD_SHOW_WINDOW: usize = 1006;
pub const CMD_OPEN_EDITOR: usize = 1010;
pub const CMD_SETTINGS: usize = 1011;
const CMD_EXIT: usize = 1099;
const CMD_HISTORY_BASE: usize = 1100;

pub struct Shared {
    pub history: VecDeque<Document>,
    pub settings: Settings,
    /// Tool / colour selection carried across editor windows.
    pub prefs: EditorPrefs,
}

impl Shared {
    pub fn doc(&self, id: u64) -> Option<&Document> {
        self.history.iter().find(|d| d.id == id)
    }
    pub fn doc_mut(&mut self, id: u64) -> Option<&mut Document> {
        self.history.iter_mut().find(|d| d.id == id)
    }
    pub fn push(&mut self, d: Document) {
        self.history.push_front(d);
        self.history.truncate(self.settings.history_size.max(1));
    }
}

pub struct App {
    shared: Rc<RefCell<Shared>>,
    editor: Option<HWND>,
    overlay: Option<HWND>,
    countdown: Option<HWND>,
    remaining: u32,
    hotkey: Option<Hotkey>,
    record_hotkey: Option<Hotkey>,
    recorder: Option<Recorder>,
    pending_record: Option<RECT>,
    /// What the overlay started by `TIMER_CAPTURE` is for.
    pending_mode: OverlayMode,
    editor_was_visible: bool,
    launcher: Option<HWND>,
    launcher_was_visible: bool,
    deferred: Vec<Deferred>,
}

thread_local! {
    static APP_ICON: HICON = crate::icon::load(false);
    static APP_ICON_SMALL: HICON = crate::icon::load(true);
}

/// Window icon (large system icon size).
pub fn app_icon() -> HICON {
    APP_ICON.with(|i| *i)
}

/// Tray icon (small system icon size).
pub fn app_icon_small() -> HICON {
    APP_ICON_SMALL.with(|i| *i)
}

/// Run the application. `startup_delay` triggers a capture right after start; otherwise the
/// launcher window is shown unless `tray_only` (or the `show_window` setting) says not to.
pub fn run(startup_delay: Option<u32>, tray_only: bool) -> Result<i32> {
    let settings = Settings::load();
    let show_window = settings.show_window && !tray_only && startup_delay.is_none();
    let hotkey = parse_hotkey(&settings.hotkey);
    let record_hotkey = parse_hotkey(&settings.record_hotkey);
    let app = App {
        shared: Rc::new(RefCell::new(Shared { history: VecDeque::new(), settings, prefs: EditorPrefs::default() })),
        editor: None,
        overlay: None,
        countdown: None,
        remaining: 0,
        hotkey,
        record_hotkey,
        recorder: None,
        pending_record: None,
        pending_mode: OverlayMode::Capture,
        editor_was_visible: false,
        launcher: None,
        launcher_was_visible: false,
        deferred: Vec::new(),
    };
    let class = WindowClass::register::<App>(&main_class(), IDC_ARROW, app_icon(), HBRUSH::default());
    let hwnd = class.create(app, "Sniper", WINDOW_EX_STYLE::default(), WS_OVERLAPPED, 0, 0, 0, 0, None)?;
    if let Some(delay) = startup_delay {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_CAPTURE, WPARAM(delay as usize), LPARAM(0));
        }
    } else if show_window {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_LAUNCHER, WPARAM(0), LPARAM(0));
        }
    }
    Ok(run_message_loop())
}

impl App {
    fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: app_icon_small(),
            ..Default::default()
        };
        let tip: Vec<u16> = "Sniper".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        nid
    }

    fn set_tray_tip(&self, hwnd: HWND) {
        let mut nid = Self::tray_data(hwnd);
        let hk = self.shared.borrow().settings.hotkey.clone();
        let tip: Vec<u16> = format!("Sniper  ({hk} でキャプチャ)").encode_utf16().take(127).collect();
        nid.szTip = [0; 128];
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn start_capture(&mut self, hwnd: HWND, delay: u32) {
        if self.overlay.is_some() || self.countdown.is_some() || self.recorder.is_some() {
            return;
        }
        self.hide_windows();
        self.pending_mode = OverlayMode::Capture;
        if delay > 0 {
            self.remaining = delay;
            self.countdown = show_countdown(delay).ok();
            unsafe {
                SetTimer(Some(hwnd), TIMER_COUNTDOWN, 1000, None);
            }
        } else {
            unsafe {
                SetTimer(Some(hwnd), TIMER_CAPTURE, HIDE_SETTLE_MS, None);
            }
        }
    }

    /// Freeze the screen and open the overlay for `pending_mode`. Runs from `TIMER_CAPTURE`, after
    /// our own windows have been hidden, and waits for the compositor so they are not in the shot.
    fn do_capture(&mut self, hwnd: HWND) {
        wait_for_compositor();
        let block = self.shared.borrow().settings.mosaic_block;
        let mode = self.pending_mode;
        let result = capture::capture_virtual_screen().and_then(|cap| show_overlay(cap, hwnd, block, mode));
        match result {
            Ok(h) => self.overlay = Some(h),
            Err(e) => {
                message_box(&format!("画面のキャプチャに失敗しました: {e}"), "Sniper");
                self.restore_editor();
            }
        }
    }

    /// Hide the editor and let the user pick the rectangle to record.
    fn start_record(&mut self, hwnd: HWND) {
        if self.overlay.is_some() || self.countdown.is_some() || self.recorder.is_some() {
            return;
        }
        self.hide_windows();
        self.pending_mode = OverlayMode::Record;
        unsafe {
            SetTimer(Some(hwnd), TIMER_CAPTURE, HIDE_SETTLE_MS, None);
        }
    }

    /// Called once the overlay is gone: start the worker thread for the chosen rectangle.
    fn begin_recording(&mut self, hwnd: HWND) {
        let Some(rect) = self.pending_record.take() else { return };
        let (fps, max_secs, cursor) = {
            let s = self.shared.borrow();
            (s.settings.record_fps, s.settings.record_max_sec, s.settings.record_cursor)
        };
        let path = std::env::temp_dir().join(format!("Sniper_rec_{}.mp4", local_stamp())).display().to_string();
        match Recorder::start(rect, path, RecordOptions { fps, max_secs, cursor }, hwnd) {
            Ok(r) => {
                self.recorder = Some(r);
                self.notify_launcher();
            }
            Err(e) => {
                message_box(&format!("録画を開始できませんでした: {e}"), "Sniper");
                self.restore_editor();
            }
        }
    }

    fn stop_record(&mut self) {
        if let Some(r) = &self.recorder {
            r.request_stop();
        }
    }

    /// The worker has finalized the file: offer to save it, then clean up.
    fn recording_done(&mut self, hwnd: HWND) {
        let Some(rec) = self.recorder.take() else { return };
        let result = rec.finish();
        self.notify_launcher();
        self.restore_editor();
        self.release_when_idle();
        let save_dir = self.shared.borrow().settings.save_dir.clone();
        self.deferred.push(Deferred::Run(Box::new(move |_| match result {
            Ok(res) => {
                let dir = if save_dir.is_empty() { dialog::videos_dir() } else { Some(save_dir) };
                let name = format!("Sniper_{}.mp4", local_stamp());
                match dialog::save_dialog(hwnd, dir.as_deref(), &name, "MP4 動画 (*.mp4)", "mp4") {
                    Some(dest) => {
                        if let Err(e) = move_file(&res.path, &dest) {
                            message_box(&format!("動画の保存に失敗しました: {e}\n一時ファイル: {}", res.path), "Sniper");
                        }
                    }
                    None => {
                        let _ = std::fs::remove_file(&res.path);
                    }
                }
            }
            Err(e) => message_box(&format!("録画に失敗しました: {e}"), "Sniper"),
        })));
    }

    /// Hide the editor and the launcher before a capture / recording starts, remembering which
    /// of them were visible so `restore_editor` can bring them back.
    fn hide_windows(&mut self) {
        let visible = |w: Option<HWND>| w.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool());
        self.editor_was_visible = visible(self.editor);
        self.launcher_was_visible = visible(self.launcher);
        for w in [self.editor, self.launcher].into_iter().flatten() {
            unsafe {
                // No fade-out: a half-transparent ghost of the window would otherwise end up
                // in the screenshot taken right after.
                let off = BOOL(1);
                let _ = DwmSetWindowAttribute(w, DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const BOOL as *const _, std::mem::size_of::<BOOL>() as u32);
                let _ = ShowWindow(w, SW_HIDE);
            }
        }
    }

    /// Bring back whatever `hide_windows` hid (after a cancel or a finished recording).
    fn restore_editor(&mut self) {
        if self.launcher_was_visible
            && let Some(l) = self.launcher
        {
            unsafe {
                let _ = ShowWindow(l, SW_SHOW);
                let _ = SetForegroundWindow(l);
            }
        }
        if self.editor_was_visible
            && let Some(e) = self.editor
        {
            unsafe {
                let _ = ShowWindow(e, SW_SHOW);
                let _ = SetForegroundWindow(e);
            }
        }
    }

    /// Show the launcher window, creating it on first use.
    fn show_launcher(&mut self, hwnd: HWND) {
        if self.launcher.is_none() {
            match launcher::create(self.shared.clone(), hwnd) {
                Ok(l) => self.launcher = Some(l),
                Err(e) => {
                    message_box(&format!("ウィンドウを開けませんでした: {e}"), "Sniper");
                    return;
                }
            }
        }
        self.notify_launcher();
        if let Some(l) = self.launcher {
            unsafe {
                let _ = ShowWindow(l, if IsIconic(l).as_bool() { SW_RESTORE } else { SW_SHOW });
                let _ = SetForegroundWindow(l);
            }
        }
    }

    /// Free the graphics stack once nothing on screen needs it. The launcher counts while visible:
    /// it keeps DirectWrite formats that die with the factory.
    fn release_when_idle(&self) {
        let launcher_visible = self.launcher.is_some_and(|l| unsafe { IsWindowVisible(l) }.as_bool());
        if self.editor.is_none() && self.overlay.is_none() && self.countdown.is_none() && self.recorder.is_none() && !launcher_visible {
            release_graphics();
        }
    }

    /// Tell the launcher whether a recording is running so its button reads 開始 / 停止.
    fn notify_launcher(&self) {
        if let Some(l) = self.launcher {
            unsafe {
                let _ = PostMessageW(Some(l), WM_APP_LAUNCHER_STATE, WPARAM(self.recorder.is_some() as usize), LPARAM(0));
            }
        }
    }

    fn open_editor(&mut self, hwnd: HWND) {
        if self.editor.is_none() {
            match create_editor(self.shared.clone(), hwnd) {
                Ok(e) => self.editor = Some(e),
                Err(e) => {
                    message_box(&format!("エディタを開けませんでした: {e}"), "Sniper");
                    return;
                }
            }
        }
        if let Some(e) = self.editor {
            unsafe {
                let _ = PostMessageW(Some(e), WM_APP_DOC_CHANGED, WPARAM(0), LPARAM(0));
                let _ = ShowWindow(e, SW_SHOW);
                let _ = SetForegroundWindow(e);
            }
        }
    }

    fn copy_history(&self, idx: usize, hwnd: HWND) {
        let s = self.shared.borrow();
        let Some(doc) = s.history.get(idx) else { return };
        match flatten(doc).and_then(|img| img.copy_to_clipboard(hwnd)) {
            Ok(()) => {}
            Err(e) => message_box(&format!("クリップボードへのコピーに失敗しました: {e}"), "Sniper"),
        }
    }

    fn show_tray_menu(&mut self) {
        let labels: Vec<String> = self.shared.borrow().history.iter().map(|d| d.label()).collect();
        let recording = self.recorder.is_some();
        self.deferred.push(Deferred::Run(Box::new(move |hwnd| unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW_WINDOW, w!("ウィンドウを表示"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            if recording {
                let _ = AppendMenuW(menu, MF_STRING, CMD_RECORD_STOP, w!("録画を停止"));
            } else {
                let _ = AppendMenuW(menu, MF_STRING, CMD_RECORD, w!("画面を録画"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE_NOW, w!("今すぐキャプチャ"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE_3, w!("3 秒後にキャプチャ"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE_5, w!("5 秒後にキャプチャ"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            if let Ok(sub) = CreatePopupMenu() {
                if labels.is_empty() {
                    let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, w!("(なし)"));
                } else {
                    for (i, l) in labels.iter().enumerate() {
                        let text = wide(&format!("{l} をコピー"));
                        let _ = AppendMenuW(sub, MF_STRING, CMD_HISTORY_BASE + i, PCWSTR(text.as_ptr()));
                    }
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("履歴"));
            }
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_EDITOR, w!("エディタを開く"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("設定ファイルを開く"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("終了"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN, pt.x, pt.y, None, hwnd, None).0;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            if cmd > 0 {
                let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(cmd as usize), LPARAM(0));
            }
        })));
    }
}

impl Window for App {
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_ADD, &Self::tray_data(hwnd));
                }
                self.set_tray_tip(hwnd);
                let hk_text = self.shared.borrow().settings.hotkey.clone();
                let registered = self.hotkey.and_then(|hk| unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, hk.mods, hk.vk).ok() });
                if let Some(hk) = self.record_hotkey {
                    let _ = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_RECORD_ID, hk.mods, hk.vk) };
                }
                if registered.is_none() && instance().is_none() {
                    let text = format!(
                        "ホットキー「{hk_text}」を登録できませんでした。\n他のアプリが使用中か、書式が不正です。\n設定ファイル: {}",
                        Settings::path().map(|p| p.display().to_string()).unwrap_or_default()
                    );
                    self.deferred.push(Deferred::Run(Box::new(move |_| message_box(&text, "Sniper"))));
                }
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &Self::tray_data(hwnd));
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_RECORD_ID);
                    if let Some(rec) = self.recorder.take() {
                        // Exiting mid-recording: keep what was recorded in the default folder.
                        if let Ok(res) = rec.finish() {
                            let dir = self.shared.borrow().settings.save_dir.clone();
                            let dir = if dir.is_empty() { dialog::videos_dir().unwrap_or_default() } else { dir };
                            let dest = std::path::Path::new(&dir).join(format!("Sniper_{}.mp4", local_stamp()));
                            let _ = move_file(&res.path, &dest.display().to_string());
                        }
                    }
                    for w in [self.editor.take(), self.launcher.take()].into_iter().flatten() {
                        let _ = DestroyWindow(w);
                    }
                    PostQuitMessage(0);
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                if wp.0 as i32 == HOTKEY_RECORD_ID {
                    if self.recorder.is_some() {
                        self.stop_record();
                    } else {
                        self.start_record(hwnd);
                    }
                } else {
                    let delay = self.shared.borrow().settings.default_delay;
                    self.start_capture(hwnd, delay);
                }
                Some(LRESULT(0))
            }
            WM_APP_RECORD_REGION => {
                self.overlay = None;
                let rect = unsafe { Box::from_raw(lp.0 as *mut RECT) };
                self.pending_record = Some(*rect);
                unsafe {
                    // Give the compositor a moment to remove the overlay before the first frame.
                    SetTimer(Some(hwnd), TIMER_RECORD_START, 150, None);
                }
                Some(LRESULT(0))
            }
            WM_APP_RECORD_STOP => {
                self.stop_record();
                Some(LRESULT(0))
            }
            WM_APP_SHOW_LAUNCHER => {
                self.show_launcher(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_LAUNCHER_HIDDEN => {
                self.release_when_idle();
                Some(LRESULT(0))
            }
            WM_APP_RECORD_DONE => {
                self.recording_done(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_CAPTURE => {
                self.start_capture(hwnd, wp.0 as u32);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_COUNTDOWN => {
                        self.remaining = self.remaining.saturating_sub(1);
                        if self.remaining == 0 {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_COUNTDOWN);
                                if let Some(c) = self.countdown.take() {
                                    let _ = DestroyWindow(c);
                                }
                                SetTimer(Some(hwnd), TIMER_CAPTURE, 120, None);
                            }
                        } else if let Some(c) = self.countdown {
                            unsafe {
                                let _ = PostMessageW(Some(c), WM_APP_COUNTDOWN_SET, WPARAM(self.remaining as usize), LPARAM(0));
                            }
                        }
                    }
                    TIMER_CAPTURE => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_CAPTURE);
                        }
                        self.do_capture(hwnd);
                    }
                    TIMER_RECORD_START => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_RECORD_START);
                        }
                        self.begin_recording(hwnd);
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_CAPTURED => {
                self.overlay = None;
                let doc = unsafe { Box::from_raw(lp.0 as *mut Document) };
                self.shared.borrow_mut().push(*doc);
                self.open_editor(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_CANCELLED => {
                self.overlay = None;
                self.restore_editor();
                self.release_when_idle();
                Some(LRESULT(0))
            }
            WM_APP_EDITOR_CLOSED => {
                self.editor = None;
                self.release_when_idle();
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                match loword(lp.0 as usize) as u32 {
                    WM_LBUTTONUP => self.show_launcher(hwnd),
                    WM_RBUTTONUP | WM_CONTEXTMENU => self.show_tray_menu(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_COMMAND => {
                let id = loword(wp.0) as usize;
                match id {
                    CMD_CAPTURE_NOW => self.start_capture(hwnd, 0),
                    CMD_CAPTURE_3 => self.start_capture(hwnd, 3),
                    CMD_CAPTURE_5 => self.start_capture(hwnd, 5),
                    CMD_RECORD => self.start_record(hwnd),
                    CMD_RECORD_STOP => self.stop_record(),
                    CMD_SHOW_WINDOW => self.show_launcher(hwnd),
                    CMD_OPEN_EDITOR => self.open_editor(hwnd),
                    CMD_SETTINGS => {
                        if let Some(p) = Settings::path() {
                            dialog::open_in_shell(&p.display().to_string());
                        }
                    }
                    CMD_EXIT => self.deferred.push(Deferred::Close),
                    i if i >= CMD_HISTORY_BASE => self.copy_history(i - CMD_HISTORY_BASE, hwnd),
                    _ => {}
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

/// `YYYYMMDD_HHMMSS` in local time, for default file names.
/// Block until the desktop compositor has presented two frames, so windows hidden just before
/// are really gone from the screen that is about to be captured.
fn wait_for_compositor() {
    unsafe {
        for _ in 0..2 {
            if DwmFlush().is_err() {
                break;
            }
        }
    }
}

fn local_stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}{:02}{:02}_{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Move a file, falling back to copy + delete across volumes.
fn move_file(from: &str, to: &str) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// Free the Direct2D stack and hand unused pages back to the OS. Called whenever no capture
/// window or editor is open, so the tray-resident process stays small.
fn release_graphics() {
    gfx::release_factories();
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

