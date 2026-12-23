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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: ViewMode::Windowed,
            width: 1280,
            height: 720,
            wrap: false,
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
            "wrap" => match value {
                "true" | "1" | "yes" => s.wrap = true,
                "false" | "0" | "no" => s.wrap = false,
                _ => {}
            },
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
        "[view]\nmode = {}\nwidth = {}\nheight = {}\nwrap = {}\n",
        mode, s.width, s.height, s.wrap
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
}
