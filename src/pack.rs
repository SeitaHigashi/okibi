use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

pub const MAX_COMPRESSED: u64 = 64 * 1024 * 1024;
pub const MAX_UNCOMPRESSED: u64 = 512 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 256;
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
pub const MAX_IMAGE_DIM: u32 = 16384;
pub const MAX_IMAGE_DECODED: u64 = 256 * 1024 * 1024;
pub const MAX_EFFECTS: usize = 16;
pub const MAX_SOURCE: usize = 64 * 1024;
pub const MAX_WALLPAPER_FRAMES: usize = 600;
/// Every frame of the longest loop at 4K (3840x2160).
pub const MAX_WALLPAPER_TOTAL_PIXELS: u64 = 3840 * 2160 * MAX_WALLPAPER_FRAMES as u64;
/// Compressed frame deltas are kept in memory while the wallpaper plays.
pub const MAX_WALLPAPER_DELTAS: usize = 1024 * 1024 * 1024;
pub const MAX_WALLPAPER_FPS: u32 = 30;
pub const DEFAULT_MAX_STEPS: u64 = 4_000_000;
pub const MAX_STEPS_LIMIT: u64 = 16_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Cover,
    Contain,
    Center,
    Tile,
}

impl Fit {
    pub fn parse(s: &str) -> Result<Fit, String> {
        match s {
            "cover" => Ok(Fit::Cover),
            "contain" => Ok(Fit::Contain),
            "center" => Ok(Fit::Center),
            "tile" => Ok(Fit::Tile),
            other => Err(format!("unknown fit '{other}' (expected cover, contain, center or tile)")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl Anchor {
    pub fn parse(s: &str) -> Result<Anchor, String> {
        let mut a = Anchor { top: false, bottom: false, left: false, right: false };
        if s.is_empty() {
            return Err("anchor must not be empty".into());
        }
        for part in s.split('-') {
            let slot = match part {
                "top" => &mut a.top,
                "bottom" => &mut a.bottom,
                "left" => &mut a.left,
                "right" => &mut a.right,
                _ => return Err(format!("unknown anchor '{part}'")),
            };
            if *slot {
                return Err(format!("duplicate anchor '{part}'"));
            }
            *slot = true;
        }
        let count = a.top as u8 + a.bottom as u8 + a.left as u8 + a.right as u8;
        if !(1..=2).contains(&count) {
            return Err(format!("anchor '{s}' must name one or two directions"));
        }
        if (a.top && a.bottom) || (a.left && a.right) {
            return Err(format!("anchor '{s}' cannot combine opposite directions"));
        }
        Ok(a)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperConfig {
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default = "default_fit")]
    pub fit: String,
    #[serde(default = "default_backdrop")]
    pub backdrop: String,
    #[serde(default)]
    pub size: Option<[u32; 2]>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub max_steps: Option<u64>,
    #[serde(default)]
    pub params: HashMap<String, f32>,
}

fn default_fit() -> String {
    "cover".to_string()
}

fn default_backdrop() -> String {
    "#000000".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureConfig {
    pub name: String,
    pub file: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectConfig {
    pub name: String,
    pub source: String,
    #[serde(default = "default_anchor")]
    pub anchor: String,
    #[serde(default = "default_margin")]
    pub margin: [f32; 2],
    pub size: [u32; 2],
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    pub max_steps: Option<u64>,
    #[serde(default)]
    pub params: HashMap<String, f32>,
}

fn default_anchor() -> String {
    "bottom-right".to_string()
}

fn default_margin() -> [f32; 2] {
    [0.0, 0.0]
}

fn default_scale() -> f32 {
    1.0
}

fn default_fps() -> u32 {
    15
}

impl EffectConfig {
    pub fn max_steps(&self) -> u64 {
        self.max_steps.unwrap_or(DEFAULT_MAX_STEPS)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeConfig {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub wallpaper: WallpaperConfig,
    #[serde(default)]
    pub texture: Vec<TextureConfig>,
    #[serde(default)]
    pub effect: Vec<EffectConfig>,
}

#[derive(Debug, Clone)]
pub struct ParsedEffect {
    pub config: EffectConfig,
    pub anchor: Anchor,
    pub fit: Fit,
    pub backdrop: [u8; 4],
    pub max_steps: u64,
}

#[derive(Debug, Clone)]
pub struct ProgramWallpaperSpec {
    pub source: String,
    pub size: Option<[u32; 2]>,
    pub fps: u32,
    pub frames: usize,
    pub max_steps: u64,
    pub params: HashMap<String, f32>,
}

#[derive(Debug, Clone)]
pub struct ValidatedPack {
    pub theme: ThemeConfig,
    pub fit: Fit,
    pub backdrop: [u8; 4],
    pub wallpaper_program: Option<ProgramWallpaperSpec>,
    pub effects: Vec<ParsedEffect>,
}

#[derive(Debug, Clone, Default)]
pub struct Pack {
    pub files: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug)]
pub enum PackError {
    Io(String),
    Invalid(String),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io(e) => write!(f, "{e}"),
            PackError::Invalid(e) => write!(f, "invalid pack: {e}"),
        }
    }
}

impl std::error::Error for PackError {}

impl From<std::io::Error> for PackError {
    fn from(e: std::io::Error) -> Self {
        PackError::Io(e.to_string())
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, PackError> {
    Err(PackError::Invalid(msg.into()))
}

/// Validates a relative archive path. Only normal components are allowed.
pub fn validate_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return Err(format!("invalid path '{path}'"));
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return Err(format!("invalid absolute path '{path}'"));
    }
    for c in p.components() {
        match c {
            Component::Normal(s) => {
                if s.is_empty() {
                    return Err(format!("invalid path '{path}'"));
                }
            }
            _ => return Err(format!("invalid path '{path}' (must be relative without '..')")),
        }
    }
    Ok(())
}

pub fn parse_color(s: &str) -> Result<[u8; 4], String> {
    let hex = s.strip_prefix('#').ok_or_else(|| format!("invalid color '{s}' (expected #RRGGBB)"))?;
    if hex.len() != 6 && hex.len() != 8 {
        return Err(format!("invalid color '{s}' (expected #RRGGBB)"));
    }
    let parse =
        |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).map_err(|_| format!("invalid color '{s}'"));
    let r = parse(0..2)?;
    let g = parse(2..4)?;
    let b = parse(4..6)?;
    let a = if hex.len() == 8 { parse(6..8)? } else { 255 };
    Ok([r, g, b, a])
}

impl Pack {
    pub fn from_file(path: &Path) -> Result<Pack, PackError> {
        let meta = std::fs::metadata(path).map_err(|e| PackError::Io(format!("{}: {e}", path.display())))?;
        if !meta.is_file() {
            return invalid(format!("{}: not a regular file", path.display()));
        }
        if meta.len() > MAX_COMPRESSED {
            return invalid(format!("{}: pack is larger than {} MiB", path.display(), MAX_COMPRESSED >> 20));
        }
        let file = std::fs::File::open(path).map_err(|e| PackError::Io(format!("{}: {e}", path.display())))?;
        let mut limited = file.take(MAX_COMPRESSED + 1);
        let mut comp = Vec::new();
        limited.read_to_end(&mut comp)?;
        if comp.len() as u64 > MAX_COMPRESSED {
            return invalid(format!("{}: pack is larger than {} MiB", path.display(), MAX_COMPRESSED >> 20));
        }
        Pack::from_compressed(&comp)
    }

    pub fn from_compressed(comp: &[u8]) -> Result<Pack, PackError> {
        let mut dec = zstd::stream::read::Decoder::new(comp).map_err(|e| PackError::Invalid(format!("zstd: {e}")))?;
        let mut raw = Vec::new();
        let mut limited = (&mut dec).take(MAX_UNCOMPRESSED + 1);
        limited.read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_UNCOMPRESSED {
            return invalid(format!("uncompressed pack is larger than {} MiB", MAX_UNCOMPRESSED >> 20));
        }
        let mut ar = tar::Archive::new(Cursor::new(raw));
        let entries = ar.entries().map_err(|e| PackError::Invalid(format!("tar: {e}")))?;
        let mut files = BTreeMap::new();
        let mut count = 0usize;
        for entry in entries {
            let mut entry = entry.map_err(|e| PackError::Invalid(format!("tar: {e}")))?;
            count += 1;
            if count > MAX_ENTRIES {
                return invalid(format!("more than {MAX_ENTRIES} tar entries"));
            }
            let etype = entry.header().entry_type();
            if !etype.is_file() {
                return invalid("tar entry is not a regular file".to_string());
            }
            let path_bytes = entry.path_bytes();
            let path = std::str::from_utf8(&path_bytes)
                .map_err(|_| PackError::Invalid("tar entry path is not UTF-8".to_string()))?
                .to_string();
            validate_path(&path).map_err(PackError::Invalid)?;
            let size = entry.header().size().map_err(|e| PackError::Invalid(format!("tar: {e}")))?;
            if size > MAX_FILE {
                return invalid(format!("tar entry '{path}' is larger than {} MiB", MAX_FILE >> 20));
            }
            if files.contains_key(&path) {
                return invalid(format!("duplicate tar entry '{path}'"));
            }
            let mut data = Vec::with_capacity(size as usize);
            let n = (&mut entry).take(MAX_FILE + 1).read_to_end(&mut data)?;
            if n as u64 > MAX_FILE {
                return invalid(format!("tar entry '{path}' is larger than {} MiB", MAX_FILE >> 20));
            }
            files.insert(path, data);
        }
        Ok(Pack { files })
    }

    pub fn from_dir(dir: &Path) -> Result<Pack, PackError> {
        if !dir.is_dir() {
            return Err(PackError::Io(format!("{}: not a directory", dir.display())));
        }
        let mut paths: Vec<(String, PathBuf)> = Vec::new();
        collect_files(dir, dir, &mut paths)?;
        paths.sort_by(|a, b| a.0.cmp(&b.0));
        if paths.len() > MAX_ENTRIES {
            return invalid(format!("directory has more than {MAX_ENTRIES} files"));
        }
        let mut files = BTreeMap::new();
        for (rel, full) in paths {
            let meta = std::fs::metadata(&full)?;
            if !meta.is_file() {
                return invalid(format!("{}: not a regular file", full.display()));
            }
            if meta.len() > MAX_FILE {
                return invalid(format!("'{rel}' is larger than {} MiB", MAX_FILE >> 20));
            }
            let data = std::fs::read(&full)?;
            files.insert(rel, data);
        }
        Ok(Pack { files })
    }

    pub fn to_compressed(&self) -> Result<Vec<u8>, PackError> {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            for (path, data) in &self.files {
                validate_path(path).map_err(PackError::Invalid)?;
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_mtime(0);
                header.set_uid(0);
                header.set_gid(0);
                header.set_entry_type(tar::EntryType::Regular);
                header.set_cksum();
                builder.append_data(&mut header, path, data.as_slice()).map_err(|e| PackError::Io(e.to_string()))?;
            }
            builder.finish().map_err(|e| PackError::Io(e.to_string()))?;
        }
        let mut comp = Vec::new();
        {
            let mut enc = zstd::stream::write::Encoder::new(&mut comp, 19).map_err(|e| PackError::Io(e.to_string()))?;
            enc.write_all(&tar_bytes).map_err(|e| PackError::Io(e.to_string()))?;
            enc.finish().map_err(|e| PackError::Io(e.to_string()))?;
        }
        if comp.len() as u64 > MAX_COMPRESSED {
            return invalid(format!("compressed pack is larger than {} MiB", MAX_COMPRESSED >> 20));
        }
        Ok(comp)
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(|v| v.as_slice())
    }

    pub fn require(&self, name: &str) -> Result<&[u8], PackError> {
        validate_path(name).map_err(PackError::Invalid)?;
        self.file(name).ok_or_else(|| PackError::Invalid(format!("missing file '{name}'")))
    }

    /// Parses theme.toml and performs all structural checks that don't need compilation.
    pub fn validate(&self) -> Result<ValidatedPack, PackError> {
        let theme_bytes = self.require("theme.toml")?;
        let text =
            std::str::from_utf8(theme_bytes).map_err(|_| PackError::Invalid("theme.toml is not UTF-8".into()))?;
        let mut theme: ThemeConfig =
            toml::from_str(text).map_err(|e| PackError::Invalid(format!("theme.toml: {e}")))?;
        if theme.format != 1 {
            return invalid(format!("unsupported format {} (expected 1)", theme.format));
        }
        if theme.name.is_empty() {
            return invalid("theme name must not be empty");
        }
        // Validate wallpaper: either a static image file or a kaze program.
        let fit = Fit::parse(&theme.wallpaper.fit).map_err(PackError::Invalid)?;
        let backdrop = parse_color(&theme.wallpaper.backdrop).map_err(PackError::Invalid)?;
        let mut wallpaper_program = None;
        match (&theme.wallpaper.file, &theme.wallpaper.program) {
            (Some(file), None) => {
                if theme.wallpaper.size.is_some()
                    || theme.wallpaper.fps.is_some()
                    || theme.wallpaper.duration.is_some()
                    || theme.wallpaper.max_steps.is_some()
                    || !theme.wallpaper.params.is_empty()
                {
                    return invalid("size/fps/duration/max_steps/params are only valid with wallpaper.program");
                }
                validate_path(file).map_err(PackError::Invalid)?;
                let wdata = self.require(file)?;
                validate_image_data(file, wdata)?;
            }
            (None, Some(program)) => {
                validate_path(program).map_err(PackError::Invalid)?;
                let src = self.require(program)?;
                if src.len() > MAX_SOURCE {
                    return invalid(format!("wallpaper program '{program}' is larger than 64 KiB"));
                }
                std::str::from_utf8(src)
                    .map_err(|_| PackError::Invalid(format!("wallpaper program '{program}' is not UTF-8")))?;
                let fps = theme.wallpaper.fps.unwrap_or(MAX_WALLPAPER_FPS);
                if fps == 0 || fps > MAX_WALLPAPER_FPS {
                    return invalid(format!("wallpaper.fps {fps} out of range 1..={MAX_WALLPAPER_FPS}"));
                }
                let duration = theme.wallpaper.duration.unwrap_or(10.0);
                if !duration.is_finite() || duration <= 0.0 {
                    return invalid(format!("wallpaper.duration {duration} must be positive"));
                }
                let frames = (duration * fps as f64).round() as usize;
                if frames == 0 || frames > MAX_WALLPAPER_FRAMES {
                    return invalid(format!("wallpaper program has {frames} frames (max {MAX_WALLPAPER_FRAMES})"));
                }
                if let Some([w, h]) = theme.wallpaper.size {
                    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
                        return invalid(format!("wallpaper.size {w}x{h} is out of range"));
                    }
                    let total = w as u64 * h as u64 * frames as u64;
                    if total > MAX_WALLPAPER_TOTAL_PIXELS {
                        return invalid(format!(
                            "wallpaper program renders {total} pixels to prepare (max {MAX_WALLPAPER_TOTAL_PIXELS})"
                        ));
                    }
                }
                let max_steps = theme.wallpaper.max_steps.unwrap_or(DEFAULT_MAX_STEPS);
                if max_steps == 0 || max_steps > MAX_STEPS_LIMIT {
                    return invalid(format!("wallpaper.max_steps {max_steps} out of range 1..={MAX_STEPS_LIMIT}"));
                }
                for (k, v) in &theme.wallpaper.params {
                    if k.is_empty() || !v.is_finite() {
                        return invalid(format!("invalid wallpaper param '{k}'"));
                    }
                }
                wallpaper_program = Some(ProgramWallpaperSpec {
                    source: program.clone(),
                    size: theme.wallpaper.size,
                    fps,
                    frames,
                    max_steps,
                    params: theme.wallpaper.params.clone(),
                });
            }
            (None, None) => return invalid("wallpaper must specify file or program"),
            (Some(_), Some(_)) => return invalid("wallpaper cannot specify both file and program"),
        }
        // Textures.
        let mut texture_names = std::collections::HashSet::new();
        for t in &theme.texture {
            if t.name.is_empty() {
                return invalid("texture name must not be empty");
            }
            if !texture_names.insert(t.name.clone()) {
                return invalid(format!("duplicate texture '{}'", t.name));
            }
            let data = self.require(&t.file)?;
            validate_image_data(&t.file, data)?;
        }
        // Effects.
        if theme.effect.len() > MAX_EFFECTS {
            return invalid(format!("more than {MAX_EFFECTS} effects"));
        }
        let mut effect_names = std::collections::HashSet::new();
        let mut effects = Vec::new();
        for e in &mut theme.effect {
            if e.name.is_empty()
                || e.name.len() > 64
                || !e.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return invalid(format!("invalid effect name '{}'", e.name));
            }
            if !effect_names.insert(e.name.clone()) {
                return invalid(format!("duplicate effect '{}'", e.name));
            }
            let anchor = Anchor::parse(&e.anchor).map_err(PackError::Invalid)?;
            if e.size[0] == 0 || e.size[1] == 0 || e.size[0] > MAX_IMAGE_DIM || e.size[1] > MAX_IMAGE_DIM {
                return invalid(format!("effect '{}': invalid size {}x{}", e.name, e.size[0], e.size[1]));
            }
            if !(0.25..=1.0).contains(&e.scale) || !e.scale.is_finite() {
                return invalid(format!("effect '{}': scale {} out of range 0.25..=1", e.name, e.scale));
            }
            if e.fps == 0 || e.fps > 60 {
                return invalid(format!("effect '{}': fps {} out of range 1..=60", e.name, e.fps));
            }
            if !(0.0..=100_000.0).contains(&e.margin[0]) || !(0.0..=100_000.0).contains(&e.margin[1]) {
                return invalid(format!("effect '{}': invalid margin", e.name));
            }
            let max_steps = e.max_steps();
            if max_steps == 0 || max_steps > MAX_STEPS_LIMIT {
                return invalid(format!(
                    "effect '{}': max_steps {max_steps} out of range 1..={MAX_STEPS_LIMIT}",
                    e.name
                ));
            }
            for (k, v) in &e.params {
                if k.is_empty() || !v.is_finite() {
                    return invalid(format!("effect '{}': invalid param '{k}'", e.name));
                }
            }
            validate_path(&e.source).map_err(PackError::Invalid)?;
            let src = self.require(&e.source)?;
            if src.len() > MAX_SOURCE {
                return invalid(format!("effect '{}': source is larger than 64 KiB", e.name));
            }
            std::str::from_utf8(src)
                .map_err(|_| PackError::Invalid(format!("effect '{}': source is not UTF-8", e.name)))?;
            effects.push(ParsedEffect { config: e.clone(), anchor, fit, backdrop, max_steps });
        }
        Ok(ValidatedPack { theme, fit, backdrop, wallpaper_program, effects })
    }
}

fn validate_image_data(name: &str, data: &[u8]) -> Result<(u32, u32), PackError> {
    let reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| PackError::Invalid(format!("image '{name}': {e}")))?;
    let format = reader.format().ok_or_else(|| PackError::Invalid(format!("image '{name}': unknown format")))?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP) {
        return invalid(format!("image '{name}': unsupported format"));
    }
    let (w, h) = reader.into_dimensions().map_err(|e| PackError::Invalid(format!("image '{name}': {e}")))?;
    check_image_dims(name, w, h)?;
    let img = image::load_from_memory_with_format(data, format)
        .map_err(|e| PackError::Invalid(format!("image '{name}': {e}")))?;
    check_image_dims(name, img.width(), img.height())?;
    Ok((img.width(), img.height()))
}

fn check_image_dims(name: &str, w: u32, h: u32) -> Result<(), PackError> {
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return invalid(format!("image '{name}': dimensions {w}x{h} exceed {MAX_IMAGE_DIM} px"));
    }
    let decoded = w as u64 * h as u64 * 4;
    if decoded > MAX_IMAGE_DECODED {
        return invalid(format!("image '{name}': decoded size exceeds {} MiB", MAX_IMAGE_DECODED >> 20));
    }
    Ok(())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), PackError> {
    let rd = std::fs::read_dir(dir).map_err(|e| PackError::Io(format!("{}: {e}", dir.display())))?;
    for entry in rd {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            return invalid(format!("{}: symlinks are not allowed", path.display()));
        }
        if ft.is_dir() {
            collect_files(root, &path, out)?;
        } else if ft.is_file() {
            let rel = path.strip_prefix(root).map_err(|_| PackError::Invalid("path escape".into()))?;
            let rel_str =
                rel.to_str().ok_or_else(|| PackError::Invalid("non UTF-8 path".to_string()))?.replace('\\', "/");
            validate_path(&rel_str).map_err(PackError::Invalid)?;
            out.push((rel_str, path));
        } else {
            return invalid(format!("{}: not a regular file", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::DynamicImage::new_rgba8(w, h);
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
        buf
    }

    fn sample_pack() -> Pack {
        let mut p = Pack::default();
        p.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "test"
[wallpaper]
file = "wallpaper.png"
[[effect]]
name = "a"
source = "effects/a.kaze"
size = [64, 32]
anchor = "top-left"
margin = [1, 2]
scale = 0.5
fps = 10
[effect.params]
speed = 0.5
"#
            .to_vec(),
        );
        p.files.insert("wallpaper.png".into(), tiny_png(4, 4));
        p.files.insert("effects/a.kaze".into(), b"fn frame(t, w, h) { clear(0,0,0,0) }".to_vec());
        p
    }

    #[test]
    fn roundtrip() {
        let p = sample_pack();
        let v = p.validate().unwrap();
        assert_eq!(v.effects.len(), 1);
        assert_eq!(v.fit, Fit::Cover);
        let comp = p.to_compressed().unwrap();
        let q = Pack::from_compressed(&comp).unwrap();
        q.validate().unwrap();
        assert_eq!(q.files, p.files);
    }

    #[test]
    fn reject_bad_paths() {
        assert!(validate_path("a/b.kaze").is_ok());
        assert!(validate_path("../a").is_err());
        assert!(validate_path("/a").is_err());
        assert!(validate_path("a/../b").is_err());
        assert!(validate_path("a\\b").is_err());
        assert!(validate_path("./a").is_err());
    }

    #[test]
    fn reject_non_regular_tar_entry() {
        let mut tar_bytes = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_bytes);
            let mut h = tar::Header::new_gnu();
            h.set_size(0);
            h.set_entry_type(tar::EntryType::Directory);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "dir/", std::io::empty()).unwrap();
            b.finish().unwrap();
        }
        let comp = zstd::encode_all(&tar_bytes[..], 1).unwrap();
        assert!(Pack::from_compressed(&comp).is_err());
    }

    #[test]
    fn reject_too_many_entries() {
        let mut p = Pack::default();
        for i in 0..(MAX_ENTRIES + 1) {
            p.files.insert(format!("f{i}"), vec![]);
        }
        let comp = p.to_compressed_bypass();
        assert!(Pack::from_compressed(&comp).is_err());
    }

    impl Pack {
        fn to_compressed_bypass(&self) -> Vec<u8> {
            let mut tar_bytes = Vec::new();
            {
                let mut builder = tar::Builder::new(&mut tar_bytes);
                for (path, data) in &self.files {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(data.len() as u64);
                    header.set_mode(0o644);
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_cksum();
                    builder.append_data(&mut header, path, data.as_slice()).unwrap();
                }
                builder.finish().unwrap();
            }
            zstd::encode_all(&tar_bytes[..], 1).unwrap()
        }
    }

    #[test]
    fn reject_bad_theme() {
        let mut p = sample_pack();
        p.files
            .insert("theme.toml".into(), b"format = 2\nname = \"x\"\n[wallpaper]\nfile=\"wallpaper.png\"\n".to_vec());
        assert!(p.validate().is_err());
        let mut p = sample_pack();
        p.files.remove("wallpaper.png");
        assert!(p.validate().is_err());
        let mut p = sample_pack();
        p.files.insert(
            "theme.toml".into(),
            b"format = 1\nname=\"x\"\n[wallpaper]\nfile=\"wallpaper.png\"\n[[effect]]\nname=\"a\"\nsource=\"effects/a.kaze\"\nsize=[10,10]\nscale=0.1\n".to_vec(),
        );
        assert!(p.validate().is_err());
    }

    #[test]
    fn program_wallpaper_validation() {
        let mut p = Pack::default();
        p.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "prog"
[wallpaper]
program = "wall.kaze"
size = [16, 8]
fps = 30
duration = 1.0
"#
            .to_vec(),
        );
        p.files.insert("wall.kaze".into(), b"fn frame(t,w,h) { clear(1,0,0,1) }".to_vec());
        let v = p.validate().unwrap();
        let spec = v.wallpaper_program.unwrap();
        assert_eq!(spec.frames, 30);
        assert_eq!(spec.fps, 30);
        assert_eq!(spec.size, Some([16, 8]));

        // Both file and program is rejected.
        let mut p2 = Pack::default();
        p2.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "bad"
[wallpaper]
file = "wall.png"
program = "wall.kaze"
"#
            .to_vec(),
        );
        p2.files.insert("wall.png".into(), tiny_png(2, 2));
        p2.files.insert("wall.kaze".into(), b"fn frame(t,w,h) { }".to_vec());
        assert!(p2.validate().is_err());

        // Unsupported fps and too many frames are rejected.
        let mut p3 = Pack::default();
        p3.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "bad"
[wallpaper]
program = "wall.kaze"
fps = 60
duration = 1.0
"#
            .to_vec(),
        );
        p3.files.insert("wall.kaze".into(), b"fn frame(t,w,h) { }".to_vec());
        assert!(p3.validate().is_err());

        let mut p4 = Pack::default();
        p4.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "bad"
[wallpaper]
program = "wall.kaze"
fps = 30
duration = 30.0
"#
            .to_vec(),
        );
        p4.files.insert("wall.kaze".into(), b"fn frame(t,w,h) { }".to_vec());
        assert!(p4.validate().is_err());

        // Program-only fields on a static wallpaper are rejected.
        let mut p5 = sample_pack();
        p5.files.insert(
            "theme.toml".into(),
            br#"
format = 1
name = "bad"
[wallpaper]
file = "wallpaper.png"
fps = 10
"#
            .to_vec(),
        );
        assert!(p5.validate().is_err());
    }

    #[test]
    fn wallpaper_program_budget_is_4k() {
        let accepts = |w: u32, h: u32| {
            let theme = format!(
                "format = 1\nname = \"big\"\n[wallpaper]\nprogram = \"wall.kaze\"\nsize = [{w}, {h}]\nfps = 30\nduration = 20.0\n"
            );
            let mut p = Pack::default();
            p.files.insert("theme.toml".into(), theme.into_bytes());
            p.files.insert("wall.kaze".into(), b"fn frame(t,w,h) { }".to_vec());
            p.validate().is_ok()
        };
        assert!(accepts(3840, 2160));
        assert!(!accepts(3840, 2161));
    }

    #[test]
    fn anchor_parse() {
        let a = Anchor::parse("bottom-right").unwrap();
        assert!(a.bottom && a.right && !a.top && !a.left);
        assert!(Anchor::parse("top").unwrap().top);
        assert!(Anchor::parse("top-bottom").is_err());
        assert!(Anchor::parse("top-left-right").is_err());
        assert!(Anchor::parse("center").is_err());
    }

    #[test]
    fn color_parse() {
        assert_eq!(parse_color("#101014").unwrap(), [0x10, 0x10, 0x14, 255]);
        assert_eq!(parse_color("#01020304").unwrap(), [1, 2, 3, 4]);
        assert!(parse_color("red").is_err());
        assert!(parse_color("#12345").is_err());
    }
}
