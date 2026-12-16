#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod capture;
mod countdown;
mod dialog;
mod doc;
mod editor;
mod gfx;
mod icon;
mod image;
mod install;
mod overlay;
mod record;
mod render;
mod settings;
mod video;
mod win;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, DispatchMessageW, FindWindowW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, TranslateMessage};
use windows::core::PCWSTR;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut startup_delay: Option<u32> = None;
    let mut tray_only = false;
    let mut portable = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--capture" => startup_delay = Some(0),
            "--tray" => tray_only = true,
            "--portable" => portable = true,
            "--install" => {
                install::install_and_launch();
                return;
            }
            "--uninstall" => {
                install::uninstall_interactive();
                return;
            }
            "--instance" => {
                // Debug aid: separate mutex / window class, no global hotkeys.
                if let Some(name) = args.get(i + 1) {
                    app::set_instance(name);
                }
                i += 1;
            }
            "--delay" => {
                startup_delay = args.get(i + 1).and_then(|v| v.parse().ok()).or(Some(0));
                i += 1;
            }
            "--selftest" => {
                selftest(args.get(i + 1).cloned().unwrap_or_else(|| "selftest.png".into()));
                return;
            }
            "--shot" => {
                // Debug aid: --shot X Y W H OUT.png
                let n: Vec<i32> = args.iter().skip(i + 1).take(4).filter_map(|v| v.parse().ok()).collect();
                if n.len() == 4 {
                    let out = args.get(i + 5).cloned().unwrap_or_else(|| "shot.png".into());
                    let r = capture::capture_rect(n[0], n[1], n[2].max(1) as u32, n[3].max(1) as u32).and_then(|img| img.save_png(&out));
                    eprintln!("shot: {r:?}");
                }
                return;
            }
            "--make-icon" => {
                // Build aid: --make-icon OUT.ico [PREVIEW_DIR]
                let out = args.get(i + 1).cloned().unwrap_or_else(|| "sniper.ico".into());
                let r = icon::write_ico(&out, args.get(i + 2).map(String::as_str));
                eprintln!("make-icon {out}: {r:?}");
                return;
            }
            "--record" => {
                // Debug aid: --record X Y W H SECONDS OUT.mp4 (no tray, no dialog)
                let n: Vec<i32> = args.iter().skip(i + 1).take(5).filter_map(|v| v.parse().ok()).collect();
                if n.len() == 5 {
                    let out = args.get(i + 6).cloned().unwrap_or_else(|| "record.mp4".into());
                    record_cli(RECT { left: n[0], top: n[1], right: n[0] + n[2].max(2), bottom: n[1] + n[3].max(2) }, n[4].max(1) as u32, out);
                }
                return;
            }
            "--mp4-frame" => {
                // Debug aid: --mp4-frame IN.mp4 OUT.png [SECONDS]
                let input = args.get(i + 1).cloned().unwrap_or_default();
                let out = args.get(i + 2).cloned().unwrap_or_else(|| "frame.png".into());
                let at = args.get(i + 3).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                let r = video::read_frame(&input, std::time::Duration::from_secs_f64(at)).and_then(|img| {
                    eprintln!("frame {}x{}", img.width, img.height);
                    img.save_png(&out)
                });
                eprintln!("mp4-frame: {r:?}");
                return;
            }
            "--countdown-demo" => {
                // Debug aid: show the countdown window on its own for N seconds, without the tray.
                countdown_demo(args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(3));
                return;
            }
            "--help" | "-h" | "/?" => {
                println!("sniper [--capture] [--delay SECONDS] [--tray] [--portable] [--install] [--uninstall]\n  --capture        start a capture immediately\n  --delay N        start a capture after N seconds\n  --tray           start in the tray without showing the window\n  --portable       run from here without offering to install\n  --install        install to %LOCALAPPDATA%\\Programs\\Sniper and start that copy\n  --uninstall      remove the installed copy, shortcut and registry entries");
                return;
            }
            _ => {}
        }
        i += 1;
    }

    // A copy started from outside the install folder (e.g. Downloads) offers to install itself.
    if app::instance().is_none() && !portable && !install::running_installed() && settings::Settings::load().install_prompt {
        match install::offer() {
            install::Choice::Install => {
                install::install_and_launch();
                return;
            }
            install::Choice::RunHere => settings::Settings::append("install_prompt", "0"),
            install::Choice::Quit => return,
        }
    }

    // Single instance: forward the request to the running instance.
    unsafe {
        let suffix = app::instance().map(|n| format!(".{n}")).unwrap_or_default();
        let mutex_name = win::wide(&format!("Local\\Sniper.SingleInstance{suffix}"));
        let mutex = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let name = win::wide(&app::main_class());
            if let Ok(existing) = FindWindowW(PCWSTR(name.as_ptr()), None) {
                // A plain relaunch (taskbar / Start menu) just brings the window up.
                match startup_delay {
                    Some(delay) => {
                        let _ = PostMessageW(Some(existing), app::WM_APP_CAPTURE, WPARAM(delay as usize), LPARAM(0));
                    }
                    None => {
                        let _ = PostMessageW(Some(existing), app::WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0));
                    }
                }
            }
            return;
        }
        if let Err(e) = app::run(startup_delay, tray_only) {
            win::message_box(&format!("起動に失敗しました: {e}"), "Sniper");
        }
        // Release the single-instance mutex before starting a freshly installed copy.
        if let Ok(m) = mutex {
            let _ = CloseHandle(m);
        }
        install::run_pending_relaunch();
    }
}

/// Debug aid: record a screen rectangle for `secs` seconds with the border and stop bar shown.
fn record_cli(rect: RECT, secs: u32, out: String) {
    let opts = record::RecordOptions { fps: 30, max_secs: secs, cursor: true };
    let rec = match record::Recorder::start(rect, out, opts, HWND::default()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("record start failed: {e}");
            return;
        }
    };
    let start = std::time::Instant::now();
    unsafe {
        while start.elapsed().as_secs_f32() < secs as f32 + 0.3 {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    match rec.finish() {
        Ok(r) => eprintln!("recorded {} frames in {:.1} s -> {}", r.frames, r.seconds, r.path),
        Err(e) => eprintln!("record failed: {e}"),
    }
}

/// Debug aid: run the countdown window alone, ticking once a second, then exit.
fn countdown_demo(secs: u32) {
    let Ok(hwnd) = countdown::show_countdown(secs) else { return };
    let start = std::time::Instant::now();
    let mut shown = secs;
    unsafe {
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let left = secs.saturating_sub(start.elapsed().as_secs() as u32);
            if left != shown {
                shown = left;
                let _ = PostMessageW(Some(hwnd), countdown::WM_APP_COUNTDOWN_SET, WPARAM(left as usize), LPARAM(0));
            }
            if start.elapsed().as_secs_f32() > secs as f32 + 0.5 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let _ = DestroyWindow(hwnd);
    }
}

/// Debug aid: capture the whole virtual screen and write PNGs without any UI.
fn selftest(out: String) {
    match capture::capture_virtual_screen() {
        Ok(cap) => {
            let t = std::time::Instant::now();
            let r = cap.image.save_png(&out);
            eprintln!("captured {}x{} at {:?}; save: {:?} ({} ms)", cap.image.width, cap.image.height, cap.origin, r, t.elapsed().as_millis());
            let base = cap.image.crop(0, 0, 800, 500);
            let mut d = doc::Document::new(&base, 0).expect("doc");
            let red = gfx::Color::rgb(229, 57, 53);
            d.add(doc::Annotation::new(doc::Kind::Stroke((0..60).map(|i| (50.0 + i as f32 * 8.0, 200.0 + (i as f32 * 0.3).sin() * 60.0)).collect()), red, 5.0));
            d.add(doc::Annotation::new(doc::Kind::Rect((100.0, 60.0), (400.0, 160.0)), red, 4.0));
            d.add(doc::Annotation::new(doc::Kind::Ellipse((450.0, 60.0), (700.0, 160.0)), gfx::Color::rgb(30, 136, 229), 4.0));
            d.add(doc::Annotation::new(doc::Kind::Arrow((100.0, 400.0), (300.0, 300.0)), gfx::Color::rgb(67, 160, 71), 5.0));
            d.add(doc::Annotation::new(doc::Kind::Mosaic((90.0, 300.0), (330.0, 420.0), d.block), red, 0.0));
            d.add(doc::Annotation::new(doc::Kind::Highlight(vec![(420.0, 250.0), (560.0, 250.0), (700.0, 320.0)]), gfx::Color::rgb(255, 235, 59).with_alpha(0.45), 24.0));
            let t = std::time::Instant::now();
            match render::flatten(&d) {
                Ok(img) => {
                    let r = img.save_png(&format!("{out}.render.png"));
                    eprintln!("flatten {}x{} block {}: {:?} ({} ms)", img.width, img.height, d.block, r, t.elapsed().as_millis());
                }
                Err(e) => eprintln!("flatten failed: {e}"),
            }
            for secs in [3u32, 2] {
                let r = countdown::preview(secs, 3, 2.0).and_then(|img| img.save_png(&format!("{out}.countdown{secs}.png")));
                eprintln!("countdown preview {secs}: {r:?}");
            }
        }
        Err(e) => eprintln!("capture failed: {e}"),
    }
}
