use std::path::Path;

use crate::animation::{self, Animation, ProgramWallpaper};
use crate::canvas::Canvas;
use crate::kaze::builtins::Texture;
use crate::kaze::{KazeError, Program};
use crate::pack::{Anchor, EffectConfig, Fit, Pack, PackError, ThemeConfig, ValidatedPack};
use crate::wallpaper::{self, Background, Wallpaper};

#[derive(Debug, Clone)]
pub struct EffectSpec {
    pub cfg: EffectConfig,
    pub anchor: Anchor,
    pub max_steps: u64,
    /// Parameter values in the same order as the sorted parameter names used at compile time.
    pub params: Vec<f32>,
    pub program: Option<Program>,
    pub error: Option<KazeError>,
}

impl EffectSpec {
    pub fn param_names(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.cfg.params.keys().cloned().collect();
        keys.sort();
        keys
    }
}

#[derive(Debug, Clone)]
pub struct LoadedTheme {
    pub theme: ThemeConfig,
    pub fit: Fit,
    pub backdrop: [u8; 4],
    /// Decoded static wallpaper; None for kaze program wallpapers.
    pub wallpaper: Option<Wallpaper>,
    /// Compiled kaze wallpaper program; prepared per output size on demand.
    pub wallpaper_program: Option<ProgramWallpaper>,
    pub textures: Vec<Texture>,
    pub texture_names: Vec<String>,
    pub effects: Vec<EffectSpec>,
}

impl LoadedTheme {
    /// Loads, validates, decodes and compiles a pack. Compilation errors are
    /// stored per effect (and optionally reported) so the caller can decide
    /// whether to reject the whole pack.
    pub fn load(path: &Path, report_errors: bool) -> Result<LoadedTheme, PackError> {
        let pack = Pack::from_file(path)?;
        LoadedTheme::from_pack(&pack, report_errors)
    }

    pub fn from_pack(pack: &Pack, report_errors: bool) -> Result<LoadedTheme, PackError> {
        let ValidatedPack { theme, fit, backdrop, wallpaper_program, effects } = pack.validate()?;
        let mut textures = Vec::new();
        let mut texture_names = Vec::new();
        for t in &theme.texture {
            let data = pack.require(&t.file)?;
            let tex = Texture::from_bytes(data).map_err(PackError::Invalid)?;
            textures.push(tex);
            texture_names.push(t.name.clone());
        }
        let (wallpaper, compiled_wallpaper) = match (&theme.wallpaper.file, wallpaper_program) {
            (Some(file), None) => {
                let wdata = pack.require(file)?;
                (Some(wallpaper::decode(wdata).map_err(PackError::Invalid)?), None)
            }
            (None, Some(spec)) => {
                let src = pack.require(&spec.source)?;
                let source = std::str::from_utf8(src).map_err(|_| PackError::Invalid("source not UTF-8".into()))?;
                let mut keys: Vec<String> = spec.params.keys().cloned().collect();
                keys.sort();
                let params: Vec<f32> = keys.iter().map(|k| spec.params[k]).collect();
                let program = Program::compile(source, &spec.source, &texture_names, &keys)
                    .map_err(|e| PackError::Invalid(e.to_string()))?;
                let wp = ProgramWallpaper {
                    program,
                    source: source.to_string(),
                    size: spec.size,
                    fps: spec.fps,
                    frames: spec.frames,
                    max_steps: spec.max_steps,
                    params,
                };
                (None, Some(wp))
            }
            _ => return Err(PackError::Invalid("theme wallpaper configuration is invalid".into())),
        };
        let mut specs = Vec::new();
        for pe in effects {
            let src = pack.require(&pe.config.source)?;
            let source = std::str::from_utf8(src).map_err(|_| PackError::Invalid("source not UTF-8".into()))?;
            let mut keys: Vec<String> = pe.config.params.keys().cloned().collect();
            keys.sort();
            let params: Vec<f32> = keys.iter().map(|k| pe.config.params[k]).collect();
            let file = pe.config.source.clone();
            let compiled = Program::compile(source, &file, &texture_names, &keys);
            let (program, error) = match compiled {
                Ok(p) => (Some(p), None),
                Err(e) => {
                    if report_errors {
                        eprintln!("{e}");
                    }
                    (None, Some(e))
                }
            };
            specs.push(EffectSpec {
                cfg: pe.config,
                anchor: pe.anchor,
                max_steps: pe.max_steps,
                params,
                program,
                error,
            });
        }
        Ok(LoadedTheme {
            theme,
            fit,
            backdrop,
            wallpaper,
            wallpaper_program: compiled_wallpaper,
            textures,
            texture_names,
            effects: specs,
        })
    }

    pub fn effect_index(&self, name: &str) -> Option<usize> {
        self.effects.iter().position(|e| e.cfg.name == name)
    }

    /// Renders the effect's frame at `width x height` buffer pixels.
    pub fn render_effect(
        &self,
        effect_index: usize,
        width: u32,
        height: u32,
        t: f32,
        background: Option<&Background>,
    ) -> Result<Canvas, KazeError> {
        let eff = &self.effects[effect_index];
        let Some(program) = &eff.program else {
            return Err(eff.error.clone().unwrap_or(KazeError {
                file: eff.cfg.source.clone(),
                line: 1,
                col: 1,
                message: "effect failed to compile".into(),
            }));
        };
        program.run_frame(width, height, t, background, &self.textures, &eff.params, eff.max_steps)
    }

    pub fn is_program_wallpaper(&self) -> bool {
        self.wallpaper_program.is_some()
    }

    /// (frames, fps, internal size) of the wallpaper program, if any.
    pub fn program_wallpaper_info(&self) -> Option<(usize, u32, Option<[u32; 2]>)> {
        self.wallpaper_program.as_ref().map(|p| (p.frames, p.fps, p.size))
    }

    /// Prepares the kaze wallpaper animation for an output of `width x height` pixels.
    pub fn prepare_wallpaper_program(&self, width: u32, height: u32) -> Result<Animation, String> {
        let Some(wp) = &self.wallpaper_program else {
            return Err("wallpaper is not a kaze program".into());
        };
        animation::prepare_program_cached(wp, &self.textures, width, height, self.fit, self.backdrop)
    }

    pub fn render_background_at(&self, width: u32, height: u32, t: f32) -> Result<Background, String> {
        if let Some(wp) = &self.wallpaper {
            wallpaper::render(wp, self.fit, self.backdrop, width, height)
        } else if let Some(prog) = &self.wallpaper_program {
            animation::render_program_frame(prog, &self.textures, width, height, t, self.fit, self.backdrop)
        } else {
            Err("theme has no wallpaper".into())
        }
    }

    pub fn render_background(&self, width: u32, height: u32) -> Result<Background, String> {
        self.render_background_at(width, height, 0.0)
    }
}
