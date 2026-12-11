//! Shell dialogs and known folders.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::*;

use crate::win::wide;

/// Show a "save as PNG" dialog and return the chosen path.
pub fn save_png_dialog(owner: HWND, default_dir: Option<&str>, default_name: &str) -> Option<String> {
    save_dialog(owner, default_dir, default_name, "PNG 画像 (*.png)", "png")
}

/// Show a save dialog for one file type (`ext` without the dot) and return the chosen path.
pub fn save_dialog(owner: HWND, default_dir: Option<&str>, default_name: &str, filter_name: &str, ext: &str) -> Option<String> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (fname, fspec, fext) = (wide(filter_name), wide(&format!("*.{ext}")), wide(ext));
        let filter = [COMDLG_FILTERSPEC { pszName: PCWSTR(fname.as_ptr()), pszSpec: PCWSTR(fspec.as_ptr()) }];
        dlg.SetFileTypes(&filter).ok()?;
        dlg.SetDefaultExtension(PCWSTR(fext.as_ptr())).ok()?;
        let name = wide(default_name);
        dlg.SetFileName(PCWSTR(name.as_ptr())).ok()?;
        if let Some(dir) = default_dir.filter(|d| !d.is_empty()) {
            let d = wide(dir);
            let item: Result<IShellItem> = SHCreateItemFromParsingName(PCWSTR(d.as_ptr()), None);
            if let Ok(item) = item {
                let _ = dlg.SetFolder(&item);
            }
        }
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub fn pictures_dir() -> Option<String> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub fn videos_dir() -> Option<String> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub fn open_in_shell(path: &str) {

    let p = wide(path);
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL);
    }
}
