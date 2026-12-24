use std::fs;
use std::io;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Windowed,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub mode: ViewMode,
    pub width: u32,
    pub height: u32,
    pub wrap: bool,
    pub max_zoom_100: bool,
    pub min_zoom_100: bool,
    pub exit_on_right_click: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: ViewMode::Windowed,
            width: 1280,
            height: 720,
            wrap: false,
            max_zoom_100: false,
            min_zoom_100: false,
            exit_on_right_click: true,
        }
    }
}

fn config_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("peekapic").join("settings.ini"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".config").join("peekapic").join("settings.ini"))
}

fn set_bool(slot: &mut bool, value: &str) {
    match value {
        "true" | "1" | "yes" => *slot = true,
        "false" | "0" | "no" => *slot = false,
        _ => {}
    }
}

fn parse_ini(text: &str) -> Settings {
    let mut s = Settings::default();
    let mut in_view = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_view = &line[1..line.len() - 1] == "view";
            continue;
        }
        if !in_view {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "mode" => match value {
                "fullscreen" => s.mode = ViewMode::Fullscreen,
                "windowed" => s.mode = ViewMode::Windowed,
                _ => {}
            },
            "width" => {
                if let Ok(v) = value.parse::<u32>() {
                    if v > 0 {
                        s.width = v;
                    }
                }
            }
            "height" => {
                if let Ok(v) = value.parse::<u32>() {
                    if v > 0 {
                        s.height = v;
                    }
                }
            }
            "wrap" => set_bool(&mut s.wrap, value),
            "max_zoom_100" => set_bool(&mut s.max_zoom_100, value),
            "min_zoom_100" => set_bool(&mut s.min_zoom_100, value),
            "exit_on_right_click" => set_bool(&mut s.exit_on_right_click, value),
            _ => {}
        }
    }
    s
}

fn format_ini(s: &Settings) -> String {
    let mode = match s.mode {
        ViewMode::Windowed => "windowed",
        ViewMode::Fullscreen => "fullscreen",
    };
    format!(
        "[view]\nmode = {}\nwidth = {}\nheight = {}\nwrap = {}\nmax_zoom_100 = {}\nmin_zoom_100 = {}\nexit_on_right_click = {}\n",
        mode,
        s.width,
        s.height,
        s.wrap,
        s.max_zoom_100,
        s.min_zoom_100,
        s.exit_on_right_click
    )
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(text) => parse_ini(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("ini.tmp");
        fs::write(&tmp, format_ini(self))?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Settings {
            mode: ViewMode::Fullscreen,
            width: 800,
            height: 600,
            wrap: true,
            max_zoom_100: true,
            min_zoom_100: true,
            exit_on_right_click: false,
        };
        let text = format_ini(&s);
        assert_eq!(parse_ini(&text), s);
    }

    #[test]
    fn defaults_on_garbage() {
        assert_eq!(parse_ini("garbage\n[foo]\nbar=1\n"), Settings::default());
    }

    #[test]
    fn wrap_default_false_and_parse() {
        assert!(!Settings::default().wrap);
        let s = parse_ini("[view]\nwrap = true\n");
        assert!(s.wrap);
        let s = parse_ini("[view]\nwrap = false\nwidth = 0\n");
        assert!(!s.wrap);
        assert_eq!(s.width, 1280);
    }

    #[test]
    fn zoom_limits_default_false_and_parse() {
        let d = Settings::default();
        assert!(!d.max_zoom_100);
        assert!(!d.min_zoom_100);
        let s = parse_ini("[view]\nmax_zoom_100 = true\nmin_zoom_100 = yes\n");
        assert!(s.max_zoom_100);
        assert!(s.min_zoom_100);
        let s = parse_ini("[view]\nmax_zoom_100 = true\nmin_zoom_100 = false\n");
        assert!(s.max_zoom_100);
        assert!(!s.min_zoom_100);
    }

    #[test]
    fn exit_on_right_click_default_true_and_parse() {
        assert!(Settings::default().exit_on_right_click);
        let s = parse_ini("[view]\nexit_on_right_click = false\n");
        assert!(!s.exit_on_right_click);
        let s = parse_ini("[view]\nexit_on_right_click = yes\n");
        assert!(s.exit_on_right_click);
    }
}
