use std::path::{Path, PathBuf};
use std::time::Instant;

use tokiwa::config::Config;
use tokiwa::pack::{Pack, PackError};
use tokiwa::theme::LoadedTheme;

const USAGE: &str = "\
Usage:
  tokiwa run [--pack <file.tkp>]
  tokiwa pack <dir> [-o <out.tkp>]
  tokiwa check <file.tkp>
  tokiwa render <file.tkp> [--effect <name>] --size WxH --t <seconds> -o <out.png> [--time]
  tokiwa --version
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = dispatch(&args) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        eprint!("{USAGE}");
        return Err(String::new());
    };
    match cmd {
        "-h" | "--help" => {
            print!("{USAGE}");
            Ok(())
        }
        "-V" | "--version" => {
            println!("tokiwa {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "run" => cmd_run(&args[1..]),
        "pack" => cmd_pack(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "render" => cmd_render(&args[1..]),
        other => Err(format!("unknown command '{other}'\n{USAGE}")),
    }
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    let mut pack_override = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pack" => {
                let Some(v) = args.get(i + 1) else {
                    return Err("run: --pack requires a file".into());
                };
                pack_override = Some(v.clone());
                i += 2;
            }
            other => return Err(format!("run: unexpected argument '{other}'")),
        }
    }
    if let Some(p) = &pack_override {
        // Fail fast on an invalid pack; effect compile errors stop only that effect.
        LoadedTheme::load(Path::new(p), true).map_err(|e| format!("run: {}: {e}", p))?;
    }
    let _ = Config::load_default()?;
    tokiwa::wayland::run_app(pack_override).map_err(|e| format!("run: {e}"))
}

fn cmd_pack(args: &[String]) -> Result<(), String> {
    let mut dir: Option<String> = None;
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                let Some(v) = args.get(i + 1) else {
                    return Err("pack: -o requires a path".into());
                };
                out = Some(v.clone());
                i += 2;
            }
            a if a.starts_with('-') => return Err(format!("pack: unknown option '{a}'")),
            a => {
                if dir.is_some() {
                    return Err("pack: expected one directory".into());
                }
                dir = Some(a.to_string());
                i += 1;
            }
        }
    }
    let Some(dir_s) = dir else {
        return Err("pack: missing directory\n".to_string() + USAGE);
    };
    let dir = Path::new(dir_s.trim_end_matches('/'));
    let pack = Pack::from_dir(dir).map_err(|e| format!("pack: {e}"))?;
    let validated = pack.validate().map_err(|e| format!("pack: {e}"))?;
    let _ = validated;
    // Compile every effect; any compile error rejects the pack here.
    let loaded = LoadedTheme::from_pack(&pack, false).map_err(|e| format!("pack: {e}"))?;
    for eff in &loaded.effects {
        if let Some(e) = &eff.error {
            return Err(e.to_string());
        }
    }
    let compressed = pack.to_compressed().map_err(|e| format!("pack: {e}"))?;
    let out_path: PathBuf = match out {
        Some(o) => PathBuf::from(o),
        None => dir.with_extension("tkp"),
    };
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|e| format!("pack: {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(&out_path, &compressed).map_err(|e| format!("pack: {}: {e}", out_path.display()))?;
    println!("wrote {}", out_path.display());
    Ok(())
}

fn cmd_check(args: &[String]) -> Result<(), String> {
    if args.len() != 1 {
        return Err(format!("check: expected one pack file\n{USAGE}"));
    }
    let path = Path::new(&args[0]);
    let pack = Pack::from_file(path).map_err(|e| check_err(path, e))?;
    pack.validate().map_err(|e| check_err(path, e))?;
    let loaded = LoadedTheme::from_pack(&pack, false).map_err(|e| check_err(path, e))?;
    println!("theme: {} (format {}, version {})", loaded.theme.name, loaded.theme.format, loaded.theme.version);
    if let Some((frames, fps, size)) = loaded.program_wallpaper_info() {
        let file = loaded.theme.wallpaper.program.as_deref().unwrap_or("?");
        match size {
            Some([w, h]) => {
                println!("wallpaper: {file} (program, {frames} frames, {fps} fps, {w}x{h} -> {:?})", loaded.fit)
            }
            None => println!("wallpaper: {file} (program, {frames} frames, {fps} fps, output size)"),
        }
    } else {
        let file = loaded.theme.wallpaper.file.as_deref().unwrap_or("?");
        println!("wallpaper: {file} ({:?})", loaded.fit);
    }
    println!("textures: {}", loaded.theme.texture.len());
    println!("effects: {}", loaded.effects.len());
    let mut failed = 0usize;
    for eff in &loaded.effects {
        let c = &eff.cfg;
        match &eff.error {
            None => println!(
                "  {}: ok ({}x{} scale {} fps {} anchor {} margin {:?})",
                c.name, c.size[0], c.size[1], c.scale, c.fps, c.anchor, c.margin
            ),
            Some(e) => {
                eprintln!("{e}");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        return Err(format!("check: {failed} effect(s) failed to compile"));
    }
    println!("ok");
    Ok(())
}

fn check_err(path: &Path, e: PackError) -> String {
    format!("check: {}: {e}", path.display())
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let mut pack: Option<String> = None;
    let mut effect: Option<String> = None;
    let mut size: Option<(u32, u32)> = None;
    let mut t: Option<f32> = None;
    let mut out: Option<String> = None;
    let mut timing = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--effect" => {
                effect = Some(need_arg(args, i, "--effect")?);
                i += 2;
            }
            "--size" => {
                let s = need_arg(args, i, "--size")?;
                size = Some(parse_size(&s)?);
                i += 2;
            }
            "--t" => {
                let s = need_arg(args, i, "--t")?;
                let v: f32 = s.parse().map_err(|_| format!("render: invalid --t '{s}'"))?;
                if !v.is_finite() || v < 0.0 {
                    return Err(format!("render: invalid --t '{s}'"));
                }
                t = Some(v);
                i += 2;
            }
            "-o" | "--output" => {
                out = Some(need_arg(args, i, "-o")?);
                i += 2;
            }
            "--time" => {
                timing = true;
                i += 1;
            }
            a if a.starts_with('-') => return Err(format!("render: unknown option '{a}'")),
            a => {
                if pack.is_some() {
                    return Err("render: expected one pack file".into());
                }
                pack = Some(a.to_string());
                i += 1;
            }
        }
    }
    let Some(pack_s) = pack else { return Err("render: missing pack file".into()) };
    let Some((w, h)) = size else { return Err("render: missing --size".into()) };
    let Some(out_s) = out else { return Err("render: missing -o".into()) };
    let t = t.unwrap_or(0.0);
    let path = Path::new(&pack_s);
    let loaded = LoadedTheme::load(path, false).map_err(|e| format!("render: {}: {e}", path.display()))?;
    let start = Instant::now();
    let (rgba, elapsed_ms) = if let Some(effect_name) = effect {
        let Some(idx) = loaded.effect_index(&effect_name) else {
            return Err(format!("render: no effect named '{effect_name}' in {}", path.display()));
        };
        let bg = loaded.render_background_at(w, h, t).map_err(|e| format!("render: {e}"))?;
        let canvas = match loaded.render_effect(idx, w, h, t, Some(&bg)) {
            Ok(c) => c,
            Err(e) => return Err(e.to_string()),
        };
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        (canvas.to_straight_rgba(), elapsed_ms)
    } else {
        let bg = loaded.render_background_at(w, h, t).map_err(|e| format!("render: {e}"))?;
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for p in &bg.pixels {
            rgba.extend_from_slice(&[((p >> 16) & 0xFF) as u8, ((p >> 8) & 0xFF) as u8, (p & 0xFF) as u8, 255]);
        }
        (rgba, elapsed_ms)
    };
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("render: invalid canvas size")?;
    let out_path = Path::new(&out_s);
    img.save(out_path).map_err(|e| format!("render: {}: {e}", out_path.display()))?;
    if timing {
        eprintln!("render: {w}x{h} in {elapsed_ms:.3} ms");
    }
    Ok(())
}

fn need_arg(args: &[String], i: usize, name: &str) -> Result<String, String> {
    args.get(i + 1).cloned().ok_or_else(|| format!("render: {name} requires a value"))
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (a, b) = s.split_once('x').ok_or_else(|| format!("render: invalid size '{s}' (expected WxH)"))?;
    let w: u32 = a.parse().map_err(|_| format!("render: invalid size '{s}'"))?;
    let h: u32 = b.parse().map_err(|_| format!("render: invalid size '{s}'"))?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("render: invalid size '{s}'"));
    }
    Ok((w, h))
}
