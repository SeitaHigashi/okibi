use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_tokiwa")
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("tokiwa-test-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_png(path: &Path, w: u32, h: u32, pixels: Vec<u8>) {
    let img = image::RgbaImage::from_raw(w, h, pixels).unwrap();
    img.save(path).unwrap();
}

fn make_pack_dir(dir: &Path, effect_src: &str) {
    std::fs::create_dir_all(dir.join("effects")).unwrap();
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    // 2x2 wallpaper: red, green, blue, white
    write_png(
        &dir.join("wallpaper.png"),
        2,
        2,
        vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255],
    );
    // 1x1 texture
    write_png(&dir.join("textures/glow.png"), 1, 1, vec![10, 20, 30, 255]);
    std::fs::write(dir.join("effects/a.kaze"), effect_src).unwrap();
    std::fs::write(
        dir.join("theme.toml"),
        r##"
format = 1
name = "t"
version = "0.1"

[wallpaper]
file = "wallpaper.png"
fit = "cover"
backdrop = "#101014"

[[texture]]
name = "glow"
file = "textures/glow.png"

[[effect]]
name = "a"
source = "effects/a.kaze"
anchor = "bottom-right"
margin = [4, 8]
size = [4, 2]
scale = 1.0
fps = 15

[effect.params]
speed = 0.5
"##,
    )
    .unwrap();
}

#[test]
fn pack_check_render_roundtrip() {
    let dir = temp_dir("roundtrip");
    let src = r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    for y in 0..h {
        let v = y / (h - 1)
        for x in 0..w {
            let u = x / (w - 1)
            plot(x, y, u, v, t, 1)
        }
    }
}
"#;
    make_pack_dir(&dir, src);
    let tkp = dir.join("t.tkp");

    let out = Command::new(bin()).args(["pack", dir.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "pack failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(tkp.exists());

    let out = Command::new(bin()).args(["check", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "check failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("theme: t"));
    assert!(stdout.contains("a: ok"));

    // Render the same frame twice; output bytes must match and pixels are deterministic.
    let png1 = dir.join("f1.png");
    let png2 = dir.join("f2.png");
    for png in [&png1, &png2] {
        let out = Command::new(bin())
            .args([
                "render",
                tkp.to_str().unwrap(),
                "--effect",
                "a",
                "--size",
                "4x2",
                "--t",
                "0.5",
                "-o",
                png.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "render failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(std::fs::read(&png1).unwrap(), std::fs::read(&png2).unwrap());
    let img = image::open(&png1).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (4, 2));
    // (0,0): u=0, v=0, blue=0.5 -> 128
    assert_eq!(img.get_pixel(0, 0).0, [0, 0, 128, 255]);
    // (3,1): u=1, v=1, blue=0.5
    assert_eq!(img.get_pixel(3, 1).0, [255, 255, 128, 255]);
    // (1,0): u=1/3, v=0
    let p = img.get_pixel(1, 0).0;
    assert!((p[0] as i32 - 85).abs() <= 1);
    assert_eq!(p[3], 255);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pack_compile_error_has_location() {
    let dir = temp_dir("compile-error");
    make_pack_dir(&dir, "fn frame(t, w, h) {\n  let x = nope(1)\n}\n");
    let tkp = dir.join("t.tkp");
    let out = Command::new(bin()).args(["pack", dir.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(!out.status.success());
    assert!(!tkp.exists());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("effects/a.kaze:2:11:"), "stderr: {err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn check_rejects_bad_pack() {
    let dir = temp_dir("bad-pack");
    let bad = dir.join("bad.tkp");
    std::fs::write(&bad, b"not a pack").unwrap();
    let out = Command::new(bin()).args(["check", bad.to_str().unwrap()]).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("check:") && !err.trim().is_empty(), "stderr: {err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pack_rejects_bad_theme() {
    let dir = temp_dir("bad-theme");
    make_pack_dir(&dir, "fn frame(t,w,h) { clear(0,0,0,0) }");
    let theme = std::fs::read_to_string(dir.join("theme.toml")).unwrap();
    std::fs::write(dir.join("theme.toml"), theme.replace("format = 1", "format = 2")).unwrap();
    let tkp = dir.join("t.tkp");
    let out = Command::new(bin()).args(["pack", dir.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(!out.status.success());
    assert!(!tkp.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn example_pack_builds_and_renders() {
    let dir = temp_dir("example");
    let tkp = dir.join("kumiko.tkp");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/kumiko");
    let out =
        Command::new(bin()).args(["pack", manifest.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "pack failed: {}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(bin()).args(["check", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "check failed: {}", String::from_utf8_lossy(&out.stderr));
    for effect in ["lantern", "pulse"] {
        let png = dir.join(format!("{effect}.png"));
        let out = Command::new(bin())
            .args([
                "render",
                tkp.to_str().unwrap(),
                "--effect",
                effect,
                "--size",
                "120x68",
                "--t",
                "0.5",
                "-o",
                png.to_str().unwrap(),
                "--time",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "render {effect} failed: {}", String::from_utf8_lossy(&out.stderr));
        assert!(png.exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn programmable_wallpaper_cli_roundtrip() {
    let dir = temp_dir("program-wallpaper");
    std::fs::create_dir_all(dir.join("effects")).unwrap();
    let src = r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 1)
    let x = round(t * 5)
    for y in 0..h {
        plot(x, y, 1, 0, 0, 1)
    }
}
"#;
    std::fs::write(dir.join("effects/wall.kaze"), src).unwrap();
    std::fs::write(
        dir.join("theme.toml"),
        r##"
format = 1
name = "prog"
version = "0.1"

[wallpaper]
program = "effects/wall.kaze"
size = [8, 4]
fit = "cover"
backdrop = "#101014"
fps = 5
duration = 0.4
max_steps = 100000
"##,
    )
    .unwrap();
    let tkp = dir.join("p.tkp");
    let out = Command::new(bin()).args(["pack", dir.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "pack failed: {}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(bin()).args(["check", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "check failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("program, 2 frames, 5 fps"), "stdout: {stdout}");

    let mut images = Vec::new();
    for (i, t) in ["0", "0.2"].iter().enumerate() {
        let png = dir.join(format!("w{i}.png"));
        let out = Command::new(bin())
            .args(["render", tkp.to_str().unwrap(), "--size", "8x4", "--t", t, "-o", png.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success(), "render failed: {}", String::from_utf8_lossy(&out.stderr));
        images.push(image::open(&png).unwrap().to_rgba8());
    }
    assert_eq!(images[0].get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(images[0].get_pixel(1, 0).0, [0, 0, 0, 255]);
    assert_eq!(images[1].get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert_eq!(images[1].get_pixel(1, 0).0, [255, 0, 0, 255]);

    // A bad wallpaper program reports file:line:col from pack.
    std::fs::write(dir.join("effects/wall.kaze"), "fn frame(t,w,h) {\n  nope(1)\n}\n").unwrap();
    let bad = dir.join("bad.tkp");
    let out = Command::new(bin()).args(["pack", dir.to_str().unwrap(), "-o", bad.to_str().unwrap()]).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("effects/wall.kaze:2:3:"), "stderr: {err}");
    assert!(!bad.exists());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn flow_example_pack_check_and_render() {
    let dir = temp_dir("flow-example");
    let tkp = dir.join("flow.tkp");
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/flow");
    let out =
        Command::new(bin()).args(["pack", manifest.to_str().unwrap(), "-o", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "pack failed: {}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(bin()).args(["check", tkp.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success(), "check failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("program, 300 frames, 30 fps, 480x270"), "stdout: {stdout}");
    for (name, t) in [("a", "0"), ("b", "2.5")] {
        let png = dir.join(format!("{name}.png"));
        let out = Command::new(bin())
            .args(["render", tkp.to_str().unwrap(), "--size", "64x36", "--t", t, "-o", png.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success(), "render failed: {}", String::from_utf8_lossy(&out.stderr));
        assert!(png.exists());
    }
    assert_ne!(std::fs::read(dir.join("a.png")).unwrap(), std::fs::read(dir.join("b.png")).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}
