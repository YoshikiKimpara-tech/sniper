//! Per-user installation, no admin rights needed: copies the exe to
//! %LOCALAPPDATA%\Programs\Sniper, adds a Start-menu shortcut and an entry in
//! Settings > Apps (so it can be uninstalled there), and can undo all of it.
//! Also owns the "start with Windows" Run-key entry.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

use crate::app;
use crate::win::wide;

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Sniper";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "Sniper";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Set by the tray's install command: launched by `main` once the message loop has ended and
/// the single-instance mutex is gone.
static RELAUNCH: OnceLock<PathBuf> = OnceLock::new();

pub fn install_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Sniper"))
}

pub fn installed_exe() -> Option<PathBuf> {
    install_dir().map(|d| d.join("sniper.exe"))
}

fn shortcut_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Microsoft\\Windows\\Start Menu\\Programs\\Sniper.lnk"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.canonicalize().map(|c| c.to_string_lossy().to_lowercase()).unwrap_or_else(|_| p.to_string_lossy().to_lowercase());
    norm(a) == norm(b)
}

/// True when this process runs from the install folder.
pub fn running_installed() -> bool {
    match (std::env::current_exe(), installed_exe()) {
        (Ok(me), Some(inst)) => same_file(&me, &inst),
        _ => false,
    }
}

pub fn is_installed() -> bool {
    installed_exe().is_some_and(|p| p.exists())
}

/// What the user chose in the install prompt.
pub enum Choice {
    Install,
    RunHere,
    Quit,
}

/// Ask whether to install (shown when a copy outside the install folder is started).
pub fn offer() -> Choice {
    let dir = install_dir().map(|d| d.display().to_string()).unwrap_or_default();
    let verb = if is_installed() { "更新" } else { "インストール" };
    let text = format!(
        "Sniper をこの PC に{verb}しますか？\n\n\
         インストール先: {dir}\n\
         スタートメニューに登録され、Windows の「設定 > アプリ」からアンインストールできます。\n\
         サインイン時にトレイへ常駐します（トレイメニューの「Windows 起動時に開始」で変更できます）。\n\
         {verb}後は、ダウンロードした exe は削除して構いません。\n\n\
         「いいえ」を選ぶと、インストールせずにこのまま実行します（次回からは聞きません）。"
    );
    let t = wide(&text);
    let r = unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Sniper"), MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON1) };
    match r {
        IDYES => Choice::Install,
        IDNO => Choice::RunHere,
        _ => Choice::Quit,
    }
}

/// Install (or update) and start the installed copy; reports the outcome in a message box.
/// Returns true when the caller should exit.
pub fn install_and_launch() -> bool {
    match install(true) {
        Ok(dest) => {
            let _ = Command::new(&dest).spawn();
            info("インストールしました。スタートメニューの「Sniper」から起動できます。\nダウンロードした exe は削除して構いません。");
            true
        }
        Err(e) => {
            error(&format!("インストールに失敗しました: {e}"));
            false
        }
    }
}

/// Copy the exe into the install folder and register it. With `stop_running`, a running instance
/// is asked to quit first so its exe can be replaced (when called from inside the running
/// instance itself, pass false: the copy source may be in use but reading it is fine).
pub fn install(stop_running: bool) -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir().ok_or("LOCALAPPDATA が見つかりません")?;
    let dest = dir.join("sniper.exe");
    let fresh = !dest.exists();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !same_file(&me, &dest) {
        if stop_running {
            stop_running_instance();
        }
        let mut last = None;
        for _ in 0..10 {
            match std::fs::copy(&me, &dest) {
                Ok(_) => {
                    last = None;
                    break;
                }
                Err(e) => {
                    last = Some(e);
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        }
        if let Some(e) = last {
            return Err(format!("{} へのコピーに失敗しました: {e}", dest.display()));
        }
    }
    create_shortcut(&dest)?;
    register_uninstall(&dest)?;
    // A fresh install starts with Windows so the tray instance is there right after sign-in;
    // an update keeps the user's choice (and re-points the Run entry at the installed copy).
    if fresh || autostart_enabled() {
        set_autostart(true)?;
    }
    Ok(dest)
}

/// Remember to start `exe` after the message loop ends (tray install command).
pub fn relaunch_after_exit(exe: PathBuf) {
    let _ = RELAUNCH.set(exe);
}

/// Called by `main` after the message loop: start the copy recorded by `relaunch_after_exit`.
pub fn run_pending_relaunch() {
    if let Some(exe) = RELAUNCH.get() {
        let _ = Command::new(exe).spawn();
    }
}

/// Confirm, then remove the shortcut, the registry entries and finally the install folder
/// (deleted by a detached `cmd` once this process has exited). Settings are kept.
pub fn uninstall_interactive() {
    let text = "Sniper をアンインストールしますか？\n\n設定ファイル（%APPDATA%\\Sniper）は残ります。";
    let t = wide(text);
    let r = unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Sniper"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) };
    if r != IDYES {
        return;
    }
    match uninstall() {
        Ok(()) => info("アンインストールしました。"),
        Err(e) => error(&format!("アンインストールに失敗しました: {e}")),
    }
}

pub fn uninstall() -> Result<(), String> {
    stop_running_instance();
    if let Some(lnk) = shortcut_path() {
        let _ = std::fs::remove_file(lnk);
    }
    let key = wide(UNINSTALL_KEY);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()));
    }
    let _ = set_autostart(false);
    if let Some(dir) = install_dir()
        && dir.exists()
    {
        // The exe cannot delete itself while it runs: let cmd do it once we are gone.
        // raw_arg: cmd would not understand the quoting that Command adds around the script.
        let script = format!("/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
        Command::new("cmd.exe").raw_arg(script).creation_flags(CREATE_NO_WINDOW).spawn().map_err(|e| format!("cmd: {e}"))?;
    }
    Ok(())
}

/// Ask a running instance (the user's normal one, not `--instance` test copies) to quit and wait
/// for it, so its exe can be replaced or removed.
fn stop_running_instance() {
    let name = wide(&app::main_class());
    let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR(name.as_ptr()), None) }) else { return };
    if hwnd == HWND::default() {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(app::CMD_EXIT), LPARAM(0));
    }
    for _ in 0..50 {
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Give the process a moment to release its exe.
    std::thread::sleep(Duration::from_millis(300));
}

fn create_shortcut(exe: &Path) -> Result<(), String> {
    let lnk = shortcut_path().ok_or("APPDATA が見つかりません")?;
    if let Some(p) = lnk.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let exe_w = wide(&exe.to_string_lossy());
    let dir_w = wide(&exe.parent().unwrap_or(exe).to_string_lossy());
    let lnk_w = wide(&lnk.to_string_lossy());
    let hr = |e: windows::core::Error| format!("ショートカット: {e}");
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(hr)?;
        link.SetPath(PCWSTR(exe_w.as_ptr())).map_err(hr)?;
        link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr())).map_err(hr)?;
        link.SetDescription(w!("Sniper screen capture")).map_err(hr)?;
        link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0).map_err(hr)?;
        let file: IPersistFile = link.cast().map_err(hr)?;
        file.Save(PCWSTR(lnk_w.as_ptr()), true).map_err(hr)?;
    }
    Ok(())
}

fn register_uninstall(exe: &Path) -> Result<(), String> {
    let dir = exe.parent().unwrap_or(exe).to_string_lossy().to_string();
    let exe_s = exe.to_string_lossy().to_string();
    let size_kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let key = create_key(UNINSTALL_KEY)?;
    let r = (|| {
        set_string(key, "DisplayName", "Sniper")?;
        set_string(key, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
        set_string(key, "Publisher", "YoshikiKimpara-tech")?;
        set_string(key, "InstallLocation", &dir)?;
        set_string(key, "DisplayIcon", &exe_s)?;
        set_string(key, "UninstallString", &format!("\"{exe_s}\" --uninstall"))?;
        set_dword(key, "NoModify", 1)?;
        set_dword(key, "NoRepair", 1)?;
        set_dword(key, "EstimatedSize", size_kb)
    })();
    unsafe {
        let _ = RegCloseKey(key);
    }
    r
}

pub fn autostart_enabled() -> bool {
    let sub = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), None, KEY_QUERY_VALUE, &mut key).is_err() {
            return false;
        }
        let found = RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, None, None).is_ok();
        let _ = RegCloseKey(key);
        found
    }
}

/// Add or remove the Run-key entry; it starts the installed copy (or this exe) in the tray.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let key = create_key(RUN_KEY)?;
    let r = if on {
        let exe = installed_exe().filter(|p| p.exists()).or_else(|| std::env::current_exe().ok()).ok_or("exe のパスが分かりません")?;
        set_string(key, RUN_VALUE, &format!("\"{}\" --tray", exe.display()))
    } else {
        let name = wide(RUN_VALUE);
        unsafe {
            let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
        }
        Ok(())
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r
}

fn create_key(sub: &str) -> Result<HKEY, String> {
    let sub_w = wide(sub);
    let mut key = HKEY::default();
    unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) }
        .ok()
        .map_err(|e| format!("レジストリ {sub}: {e}"))?;
    Ok(key)
}

fn set_string(key: HKEY, name: &str, value: &str) -> Result<(), String> {
    let n = wide(name);
    let v = wide(value);
    let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
    unsafe { RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes)) }.ok().map_err(|e| format!("レジストリ {name}: {e}"))
}

fn set_dword(key: HKEY, name: &str, value: u32) -> Result<(), String> {
    let n = wide(name);
    unsafe { RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_DWORD, Some(&value.to_le_bytes())) }.ok().map_err(|e| format!("レジストリ {name}: {e}"))
}

pub fn info(text: &str) {
    let t = wide(text);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Sniper"), MB_OK | MB_ICONINFORMATION);
    }
}

fn error(text: &str) {
    crate::win::message_box(text, "Sniper");
}
