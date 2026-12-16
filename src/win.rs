//! Thin helpers over Win32: window class registration, per-window state storage,
//! string conversion and small geometry utilities.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{HBRUSH, InvalidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() }
}

pub fn loword(v: usize) -> u16 {
    (v & 0xffff) as u16
}
pub fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xffff) as u16
}
pub fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    let v = lp.0 as u32;
    ((v & 0xffff) as i16 as i32, ((v >> 16) & 0xffff) as i16 as i32)
}

pub fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32)
}

pub fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn err(msg: &str) -> Error {
    Error::new(E_FAIL, msg)
}

/// Something that can be driven by a window procedure.
pub trait Window: Sized + 'static {
    /// Handle a message. Return `None` to fall through to `DefWindowProcW`.
    fn message(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT>;

    /// Work that must run after the state borrow has been released
    /// (modal dialogs, destroying this very window, ...).
    fn deferred(&mut self) -> Vec<Deferred> {
        Vec::new()
    }
}

/// Actions executed by the window procedure once the state is no longer borrowed.
pub enum Deferred {
    Close,
    Run(Box<dyn FnOnce(HWND)>),
}

pub struct WindowClass {
    pub name: Vec<u16>,
}

impl WindowClass {
    pub fn register<T: Window>(name: &str, cursor: PCWSTR, icon: HICON, background: HBRUSH) -> Self {
        let name = wide(name);
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(wndproc::<T>),
                hInstance: hinstance(),
                hIcon: icon,
                hCursor: LoadCursorW(None, cursor).unwrap_or_default(),
                hbrBackground: background,
                lpszClassName: PCWSTR(name.as_ptr()),
                hIconSm: icon,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        WindowClass { name }
    }

    /// Create a window whose state is `state`. The state is boxed and owned by the
    /// window until `WM_NCDESTROY`.
    #[allow(clippy::too_many_arguments)]
    pub fn create<T: Window>(
        &self,
        state: T,
        title: &str,
        ex_style: WINDOW_EX_STYLE,
        style: WINDOW_STYLE,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Option<HWND>,
    ) -> Result<HWND> {
        let boxed: Box<RefCell<T>> = Box::new(RefCell::new(state));
        let ptr = Box::into_raw(boxed);
        let title = wide(title);
        let r = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(self.name.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
                x,
                y,
                w,
                h,
                parent,
                None,
                Some(hinstance()),
                Some(ptr as *const _),
            )
        };
        match r {
            Ok(hwnd) => {
                // None of our windows take text input. Without an IME context, focus moving to
                // or from them does not flip the input mode, so Windows 11 does not flash its big
                // A / あ indicator, which otherwise lands in the screenshot taken right after.
                unsafe {
                    let _ = ImmAssociateContext(hwnd, HIMC::default());
                }
                Ok(hwnd)
            }
            Err(e) => {
                unsafe { drop(Box::from_raw(ptr)) };
                Err(e)
            }
        }
    }
}

unsafe extern "system" fn wndproc<T: Window>(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = lp.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RefCell<T>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let cell = &*ptr;
        let (result, deferred) = match cell.try_borrow_mut() {
            Ok(mut state) => {
                let r = state.message(hwnd, msg, wp, lp);
                let d = state.deferred();
                (r, d)
            }
            // Re-entrant message while the state is borrowed: let Windows handle it.
            Err(_) => (None, Vec::new()),
        };
        let ret = match result {
            Some(r) => r,
            None => DefWindowProcW(hwnd, msg, wp, lp),
        };
        for d in deferred {
            match d {
                Deferred::Close => {
                    let _ = DestroyWindow(hwnd);
                }
                Deferred::Run(f) => f(hwnd),
            }
        }
        ret
    }
}

/// Run the thread message loop until `WM_QUIT`.
pub fn run_message_loop() -> i32 {
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        msg.wParam.0 as i32
    }
}

/// Virtual screen rectangle in physical pixels (all monitors).
pub fn virtual_screen() -> RECT {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }
}

/// Work area of the monitor containing the cursor.
pub fn work_area_at_cursor() -> RECT {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT { left: 0, top: 0, right: 1280, bottom: 720 }
        }
    }
}

pub fn message_box(text: &str, caption: &str) {
    let t = wide(text);
    let c = wide(caption);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), MB_OK | MB_ICONERROR);
    }
}
