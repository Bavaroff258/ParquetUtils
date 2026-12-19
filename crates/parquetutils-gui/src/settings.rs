use std::fs;
use std::path::{Path, PathBuf};

use crate::theme::{FontSettings, ThemeMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererPref {
    #[default]
    Auto,
    Glow,
    Wgpu,
}

impl RendererPref {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (consigliato)",
            Self::Glow => "Glow (OpenGL)",
            Self::Wgpu => {
                if cfg!(target_os = "macos") {
                    "Wgpu (Metal)"
                } else {
                    "Wgpu (DX12/Vulkan)"
                }
            }
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Glow => "glow",
            Self::Wgpu => "wgpu",
        }
    }

    fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "glow" => Self::Glow,
            "wgpu" => Self::Wgpu,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub fonts: FontSettings,
    pub renderer: RendererPref,
    pub pool_mib: Option<usize>,
    pub threads: Option<usize>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Light,
            fonts: FontSettings::default(),
            renderer: RendererPref::Auto,
            pool_mib: None,
            threads: None,
        }
    }
}

impl AppSettings {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn save(&self) {
        let Some(path) = config_path() else {
            return;
        };
        let _ = self.save_to(&path);
    }

    fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&content)
    }

    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.serialize())
    }

    fn parse(raw: &str) -> Self {
        let mut s = Self::default();
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "theme" => {
                    s.theme = if val.eq_ignore_ascii_case("dark") {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                }
                "ui_font" => {
                    if let Ok(sz) = val.parse::<f32>() {
                        s.fonts.ui_size = sz.clamp(11.0, 22.0);
                    }
                }
                "view_font" => {
                    if let Ok(sz) = val.parse::<f32>() {
                        s.fonts.view_size = sz.clamp(10.0, 22.0);
                    }
                }
                "renderer" => {
                    s.renderer = RendererPref::from_str(val);
                }
                "pool_mib" => {
                    s.pool_mib = if val.eq_ignore_ascii_case("auto") {
                        None
                    } else {
                        val.parse::<usize>().ok().filter(|&n| n >= 256)
                    };
                }
                "threads" => {
                    s.threads = if val.eq_ignore_ascii_case("auto") {
                        None
                    } else {
                        val.parse::<usize>().ok().filter(|&n| n >= 1)
                    };
                }
                _ => {}
            }
        }
        s
    }

    fn serialize(&self) -> String {
        let theme = match self.theme {
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        };
        let pool = self
            .pool_mib
            .map(|n| n.to_string())
            .unwrap_or_else(|| "auto".to_string());
        let threads = self
            .threads
            .map(|n| n.to_string())
            .unwrap_or_else(|| "auto".to_string());
        format!(
            "theme={theme}\nui_font={:.1}\nview_font={:.1}\nrenderer={}\npool_mib={pool}\nthreads={threads}\n",
            self.fonts.ui_size,
            self.fonts.view_size,
            self.renderer.as_str(),
        )
    }
}

fn config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join("Library").join("Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));

    base.map(|dir| dir.join("ParquetUtils").join("settings.cfg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let orig = AppSettings {
            theme: ThemeMode::Dark,
            fonts: FontSettings {
                ui_size: 16.5,
                view_size: 15.0,
            },
            renderer: RendererPref::Glow,
            pool_mib: Some(4096),
            threads: Some(4),
        };
        let parsed = AppSettings::parse(&orig.serialize());
        assert_eq!(parsed, orig);
    }
}
