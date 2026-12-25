use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub theme: Option<String>,
    #[serde(default = "default_max_fps")]
    pub max_fps: u32,
    #[serde(default)]
    pub outputs: HashMap<String, OutputConfig>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    pub theme: Option<String>,
}

fn default_max_fps() -> u32 {
    15
}

impl Default for Config {
    fn default() -> Self {
        Config { theme: None, max_fps: default_max_fps(), outputs: HashMap::new() }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
        let mut cfg: Config = toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e))?;
        if cfg.max_fps == 0 {
            return Err(format!("{}: max_fps must be at least 1", path.display()));
        }
        if cfg.max_fps > 60 {
            cfg.max_fps = 60;
        }
        Ok(cfg)
    }

    pub fn load_default() -> Result<Config, String> {
        let path = config_dir().join("config.toml");
        if path.exists() {
            Config::load(&path)
        } else {
            Ok(Config::default())
        }
    }

    /// Which theme (name or path) applies to an output.
    pub fn theme_for_output(&self, output_name: Option<&str>, pack_override: Option<&str>) -> Option<String> {
        if let Some(p) = pack_override {
            return Some(p.to_string());
        }
        if let Some(name) = output_name {
            if let Some(o) = self.outputs.get(name) {
                if let Some(t) = &o.theme {
                    return Some(t.clone());
                }
            }
        }
        self.theme.clone()
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("tokiwa");
        }
    }
    home_dir().join(".config/tokiwa")
}

pub fn data_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_DATA_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("tokiwa");
        }
    }
    home_dir().join(".local/share/tokiwa")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Resolves a theme name or path: an existing path or one containing '/'
/// is used as-is, otherwise `~/.local/share/tokiwa/themes/<name>.tkp`.
pub fn resolve_theme(spec: &str) -> PathBuf {
    let direct = PathBuf::from(spec);
    if spec.contains('/') || spec.starts_with('.') || spec.ends_with(".tkp") {
        return direct;
    }
    if direct.is_file() {
        return direct;
    }
    data_dir().join("themes").join(format!("{spec}.tkp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_config_and_override() {
        let cfg: Config = toml::from_str(
            r#"
theme = "kumiko"
max_fps = 12

[outputs."DP-1"]
theme = "kumiko-small"
"#,
        )
        .unwrap();
        assert_eq!(cfg.max_fps, 12);
        assert_eq!(cfg.theme_for_output(None, None).as_deref(), Some("kumiko"));
        assert_eq!(cfg.theme_for_output(Some("DP-1"), None).as_deref(), Some("kumiko-small"));
        assert_eq!(cfg.theme_for_output(Some("DP-2"), None).as_deref(), Some("kumiko"));
        assert_eq!(cfg.theme_for_output(Some("DP-1"), Some("x.tkp")).as_deref(), Some("x.tkp"));
    }

    #[test]
    fn defaults() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.max_fps, 15);
        assert!(cfg.theme.is_none());
    }
}
