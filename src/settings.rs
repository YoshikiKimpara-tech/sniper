//! Settings stored as a tiny `key = value` file under %APPDATA%\Sniper.

use std::path::PathBuf;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Debug)]
pub struct Settings {
    pub hotkey: String,
    pub default_delay: u32,
    pub save_dir: String,
    pub history_size: usize,
    pub mosaic_block: u32,
    pub record_hotkey: String,
    pub record_fps: u32,
    pub record_max_sec: u32,
    pub record_cursor: bool,
    pub show_window: bool,
    /// Offer to install when started from outside the install folder.
    pub install_prompt: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkey: "Ctrl+Alt+P".into(),
            default_delay: 0,
            save_dir: String::new(),
            history_size: 5,
            mosaic_block: 0,
            record_hotkey: "Ctrl+Alt+R".into(),
            record_fps: 30,
            record_max_sec: 600,
            record_cursor: true,
            show_window: true,
            install_prompt: true,
        }
    }
}

const TEMPLATE: &str = "# Sniper settings
# hotkey: global shortcut that starts a capture, e.g. Ctrl+Alt+P, Ctrl+Shift+S, F9, PrintScreen
hotkey = Ctrl+Alt+P
# default_delay: seconds to wait before capturing when the hotkey is pressed (0, 3, 5, ...)
default_delay = 0
# save_dir: folder offered by the save dialog (empty = Pictures)
save_dir =
# history_size: number of recent captures kept in memory
history_size = 5
# mosaic_block: mosaic block size in pixels (0 = automatic)
mosaic_block = 0
# record_hotkey: global shortcut that starts / stops a screen recording
record_hotkey = Ctrl+Alt+R
# record_fps: recording frame rate (5-60)
record_fps = 30
# record_max_sec: recordings stop automatically after this many seconds
record_max_sec = 600
# record_cursor: include the mouse cursor in recordings (1 / 0)
record_cursor = 1
# show_window: show the Sniper window at start-up (0 = start in the tray only)
show_window = 1
# install_prompt: offer to install when a copy outside the install folder is started (1 / 0)
install_prompt = 1
";

impl Settings {
    pub fn path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(appdata).join("Sniper").join("settings.ini"))
    }

    pub fn load() -> Settings {
        let mut s = Settings::default();
        let Some(path) = Self::path() else { return s };
        match std::fs::read_to_string(&path) {
            Ok(text) => s.apply(&text),
            Err(_) => {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&path, TEMPLATE);
            }
        }
        s
    }

    /// Append `key = value` to the settings file (the last occurrence of a key wins).
    pub fn append(key: &str, value: &str) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("{key} = {value}\n"));
        let _ = std::fs::write(&path, text);
    }

    pub fn apply(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "hotkey" => {
                    if !v.is_empty() {
                        self.hotkey = v.to_string();
                    }
                }
                "default_delay" => self.default_delay = v.parse().unwrap_or(0),
                "save_dir" => self.save_dir = v.trim_matches('"').to_string(),
                "history_size" => self.history_size = v.parse::<usize>().unwrap_or(5).clamp(1, 20),
                "mosaic_block" => self.mosaic_block = v.parse().unwrap_or(0),
                "record_hotkey" => {
                    if !v.is_empty() {
                        self.record_hotkey = v.to_string();
                    }
                }
                "record_fps" => self.record_fps = v.parse::<u32>().unwrap_or(30).clamp(5, 60),
                "record_max_sec" => self.record_max_sec = v.parse::<u32>().unwrap_or(600).clamp(5, 7200),
                "record_cursor" => self.record_cursor = truthy(v),
                "show_window" => self.show_window = truthy(v),
                "install_prompt" => self.install_prompt = truthy(v),
                _ => {}
            }
        }
    }
}

fn truthy(v: &str) -> bool {
    !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: HOT_KEY_MODIFIERS,
    pub vk: u32,
}

/// Parse strings like `Ctrl+Alt+P`, `Shift+F9`, `PrintScreen`.
pub fn parse_hotkey(s: &str) -> Option<Hotkey> {
    let mut mods = MOD_NOREPEAT;
    let mut vk = None;
    for part in s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" => mods |= MOD_WIN,
            key => vk = Some(parse_key(key)?),
        }
    }
    Some(Hotkey { mods, vk: vk? })
}

fn parse_key(k: &str) -> Option<u32> {
    let bytes = k.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_alphanumeric()) {
        return Some(bytes[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n) {
            return Some(VK_F1.0 as u32 + n - 1);
        }
    let vk = match k {
        "printscreen" | "prtsc" | "print" | "snapshot" => VK_SNAPSHOT,
        "insert" | "ins" => VK_INSERT,
        "delete" | "del" => VK_DELETE,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "pause" => VK_PAUSE,
        "space" => VK_SPACE,
        "scrolllock" => VK_SCROLL,
        "numlock" => VK_NUMLOCK,
        _ => return None,
    };
    Some(vk.0 as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hotkeys() {
        let h = parse_hotkey("Ctrl+Alt+P").unwrap();
        assert_eq!(h.vk, 'P' as u32);
        assert!(h.mods.contains(MOD_CONTROL) && h.mods.contains(MOD_ALT));
        assert_eq!(parse_hotkey("PrintScreen").unwrap().vk, VK_SNAPSHOT.0 as u32);
        assert_eq!(parse_hotkey("shift+f9").unwrap().vk, VK_F1.0 as u32 + 8);
        assert!(parse_hotkey("Ctrl+").is_none());
    }

    #[test]
    fn applies_settings() {
        let mut s = Settings::default();
        s.apply("hotkey = F9\n# c\ndefault_delay = 3\nhistory_size = 99\nsave_dir = \"C:\\x\"\nrecord_fps = 999\nrecord_cursor = off\nshow_window = 0\ninstall_prompt = 0\n");
        assert_eq!(s.hotkey, "F9");
        assert_eq!(s.default_delay, 3);
        assert_eq!(s.history_size, 20);
        assert_eq!(s.save_dir, "C:\\x");
        assert_eq!(s.record_fps, 60);
        assert!(!s.record_cursor);
        assert!(!s.show_window);
        assert!(!s.install_prompt);
        assert_eq!(s.record_hotkey, "Ctrl+Alt+R");
    }
}
