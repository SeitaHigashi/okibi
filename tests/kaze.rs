use okibi::canvas::Canvas;
use okibi::kaze::builtins::Texture;
use okibi::kaze::{fbm2, hash1, hash2, noise1, noise2, Op, Program};
use okibi::pack::Fit;
use okibi::wallpaper::{render as render_wall, Wallpaper};

fn compile(src: &str) -> Program {
    Program::compile(src, "test.kaze", &[], &[]).unwrap()
}

fn compile_res(src: &str, tex: &[String], params: &[String]) -> Program {
    Program::compile(src, "test.kaze", tex, params).unwrap()
}

#[test]
fn noise_expected_values_locked() {
    // Expected values are part of the specification (docs/design.md 5.5).
    // Changing the noise implementation requires updating these values too.
    let close = |a: f32, b: f32, name: &str| assert!((a - b).abs() < 1e-6, "{name}: {a} != {b}");
    close(hash1(0.0), 0.000000000, "hash1(0)");
    close(hash1(1.0), 0.499_691_6, "hash1(1)");
    close(hash1(-3.0), 0.791_641_2, "hash1(-3)");
    close(hash2(1.0, 2.0), 0.914_463_7, "hash2(1,2)");
    close(hash2(-1.5, 0.25), 0.291_971_2, "hash2(-1.5,0.25)");
    close(noise1(0.25), 0.078_076_81, "noise1(0.25)");
    close(noise2(0.25, 0.75), 0.543_206_16, "noise2(0.25,0.75)");
    close(fbm2(0.5, 0.5, 3.0), 0.320_818_72, "fbm2(0.5,0.5,3)");
}

#[test]
fn basic_plot_and_clear() {
    let p = compile(
        r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    for y in 0..h {
        for x in 0..w {
            if x < 2 && y < 2 {
                plot(x, y, 1, 0.5, 0.25, 1)
            }
        }
    }
}
"#,
    );
    let c = p.run_frame(4, 4, 0.0, None, &[], &[], 1_000_000).unwrap();
    let i = 0;
    assert_eq!(&c.data[i..i + 4], &[64, 128, 255, 255]);
    let i = (4 + 1) * 4;
    assert_eq!(&c.data[i..i + 4], &[64, 128, 255, 255]);
    let i = 2 * 4;
    assert_eq!(&c.data[i..i + 4], &[0, 0, 0, 0]);
}

#[test]
fn functions_consts_and_control_flow() {
    let p = compile(
        r#"
const TWO = 2
const FOUR = TWO * TWO

fn add(a, b) {
    return a + b
}

fn frame(t, w, h) {
    var sum = 0
    var i = 0
    while i < 5 {
        i = i + 1
        if i == 2 {
            continue
        }
        if i == 5 {
            break
        }
        sum = sum + i
    }
    // sum = 1 + 3 + 4 = 8
    let v = add(sum, FOUR) // 12
    if v == 12 {
        plot(0, 0, 1, 0, 0, 1)
    } else {
        plot(0, 0, 0, 1, 0, 1)
    }
}
"#,
    );
    let c = p.run_frame(2, 2, 0.0, None, &[], &[], 100_000).unwrap();
    assert_eq!(&c.data[0..4], &[0, 0, 255, 255]);
}

#[test]
fn loops_break_continue_and_mod() {
    let p = compile(
        r#"
fn frame(t, w, h) {
    var n = 0
    for i in 0..10 {
        if i % 2 != 0 {
            continue
        }
        n = n + 1
    }
    // 0,2,4,6,8 -> 5
    let m = -1 % 3 // floor modulo -> 2
    // 5 * 100 + 2 = 502 -> red = 1, green = 0.5
    if n == 5 && m == 2 {
        clear(1, 0.5, 0, 1)
    }
}
"#,
    );
    let c = p.run_frame(1, 1, 0.0, None, &[], &[], 100_000).unwrap();
    assert_eq!(&c.data[0..4], &[0, 128, 255, 255]);
}

#[test]
fn short_circuit_and_or() {
    let p = compile(
        r#"
fn z() {
    plot(0, 0, 1, 0, 0, 1)
    return 0
}
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    let a = 0 && z()
    let b = 1 || z()
    let c = 2 && 3
    if a == 0 && b == 1 && c == 1 {
        plot(1, 0, 0, 1, 0, 1)
    }
}
"#,
    );
    let c = p.run_frame(2, 1, 0.0, None, &[], &[], 100_000).unwrap();
    // z() was never called due to short circuit.
    assert_eq!(c.data[3], 0);
    let i = 4;
    assert_eq!(&c.data[i..i + 4], &[0, 255, 0, 255]);
}

#[test]
fn compile_errors_with_location() {
    let e = Program::compile("fn frame(t,w,h) {\n  x = 1\n}", "a.kaze", &[], &[]).unwrap_err();
    assert_eq!((e.file.as_str(), e.line, e.col), ("a.kaze", 2, 3));
    assert!(e.to_string().starts_with("a.kaze:2:3:"));

    let e = Program::compile("fn frame(t,w,h) {\n let x = 1\n x = 2\n}", "a.kaze", &[], &[]).unwrap_err();
    assert_eq!((e.line, e.col), (3, 2));
    assert!(e.message.contains("immutable"));

    let e = Program::compile("fn frame(t,w,h) { let x = 1 + }", "a.kaze", &[], &[]).unwrap_err();
    assert_eq!(e.line, 1);

    let e = Program::compile("fn f(x) { return f(x) }\nfn frame(t,w,h) { f(1) }", "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("recursive"));

    let e = Program::compile("fn frame(t,w,h) { break }", "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("break"));

    let e = Program::compile("fn f() { return 0 }", "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("frame"));

    let e = Program::compile("fn frame(t,w,h) { tex(\"x\", 0, 0) }", "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("unknown function"));

    let e = Program::compile("fn frame(t,w,h) { tex_r(\"x\", 0, 0) }", "a.kaze", &[], &[]).unwrap_err();
    assert_eq!((e.line, e.col), (1, 25));
    assert!(e.message.contains("unknown texture"));

    let e = Program::compile("fn frame(t,w,h) { param(\"x\") }", "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("unknown parameter"));
}

#[test]
fn too_many_locals_and_functions() {
    let mut src = String::from("fn frame(t,w,h) {\n");
    for i in 0..65 {
        src.push_str(&format!("let v{i} = {i}\n"));
    }
    src.push_str("}\n");
    let e = Program::compile(&src, "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("too many local variables"));

    let mut src = String::new();
    for i in 0..65 {
        src.push_str(&format!("fn f{i}() {{ return 0 }}\n"));
    }
    src.push_str("fn frame(t,w,h) { return 0 }\n");
    let e = Program::compile(&src, "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("too many functions"));
}

#[test]
fn budget_exceeded_reports_location() {
    let p = compile("fn frame(t,w,h) {\n  var x = 0\n  while 1 {\n    x = x + 1\n  }\n}");
    let err = p.run_frame(2, 2, 0.0, None, &[], &[], 100).unwrap_err();
    assert!(err.message.contains("step budget"));
    assert_eq!(err.file, "test.kaze");
    assert!(err.line >= 3 && err.line <= 4);
}

#[test]
fn textures_and_params() {
    let tex = vec!["glow".to_string()];
    let params = vec!["speed".to_string()];
    let p = compile_res(
        r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    let s = param("speed")
    let tw = tex_w("glow")
    let th = tex_h("glow")
    if tw == 2 && th == 2 {
        let r = tex_r("glow", 0, 0)
        let g = tex_g("glow", 0.75, 0)
        let a = tex_a("glow", 0, 0)
        plot(0, 0, r, g, s, a)
    }
}
"#,
        &tex,
        &params,
    );
    let texture = Texture::from_rgba(2, 2, vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0, 0, 0, 255, 255]);
    let mut c = Canvas::new(1, 1);
    p.run(&mut c, 0.0, None, &[texture], &[0.5], 10_000).unwrap();
    assert_eq!(c.data[3], 255);
    assert_eq!(c.data[2], 255);
    assert_eq!(c.data[1], 255);
}

#[test]
fn background_sampling() {
    let wp = Wallpaper { width: 1, height: 1, rgba: vec![100, 150, 200, 255] };
    let bg = render_wall(&wp, Fit::Cover, [0, 0, 0, 255], 2, 2).unwrap();
    let p = compile(
        r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    plot(0, 0, bg_r(0, 0), bg_g(0, 1), bg_b(1, 1), 1)
    plot(1, 0, bg_r(-1, 0), bg_g(5, 5), bg_b(0, 0), 1)
}
"#,
    );
    let c = p.run_frame(2, 1, 0.0, Some(&bg), &[], &[], 10_000).unwrap();
    assert_eq!(&c.data[0..4], &[200, 150, 100, 255]);
    // Out of range samples are 0.
    assert_eq!(&c.data[4..8], &[200, 0, 0, 255]);
}

#[test]
fn deterministic_output() {
    let p = compile(
        r#"
fn frame(t, w, h) {
    clear(0, 0, 0, 1)
    for y in 0..h {
        for x in 0..w {
            let n = fbm2(x / w + t, y / h, 3)
            plot(x, y, n, n, n, 1)
        }
    }
}
"#,
    );
    let a = p.run_frame(8, 8, 0.5, None, &[], &[], 1_000_000).unwrap();
    let b = p.run_frame(8, 8, 0.5, None, &[], &[], 1_000_000).unwrap();
    assert_eq!(a.data, b.data);
    let c = p.run_frame(8, 8, 0.6, None, &[], &[], 1_000_000).unwrap();
    assert_ne!(a.data, c.data);
}

#[test]
fn depth_limit() {
    let mut src = String::new();
    // f0 calls f1 calls ... f33 -> depth 34 > 32
    for i in 0..34 {
        src.push_str(&format!("fn f{i}() {{ return f{}() }}\n", i + 1));
    }
    src.push_str("fn f34() { return 0 }\n");
    src.push_str("fn frame(t,w,h) { return f0() }\n");
    let e = Program::compile(&src, "a.kaze", &[], &[]).unwrap_err();
    assert!(e.message.contains("depth"));
}

const HELPERS: &str = "
fn glow(v) {
    if v > 6 { return 0.2 }
    v = v * 0.1
    let s = sin(v)
    return s * s + sq(v)
}
fn sq(v) { return v * v }
fn pick(a, b) {
    var best = 0
    for i in 0..4 {
        if hash2(a + i, b) > 0.6 { return i }
        best = max(best, sq(hash1(b + i)))
    }
    return best
}
fn dot(x, y) {
    if x % 3 == 0 { return }
    plot(x, y, 0.3, x / 150, 1, 0.5)
}";

/// The same program without batches, as the reference.
fn scalar(p: &Program) -> Program {
    let mut p = p.clone();
    for instr in p.functions.iter_mut().flat_map(|f| &mut f.code) {
        if let Op::LoopStart { slot, .. } = instr.op {
            instr.op = Op::Load(slot);
        }
    }
    p
}

#[test]
fn batched_loops_match_the_scalar_vm() {
    let tex = Texture::from_rgba(2, 2, (0..16).map(|i| i * 16).collect());
    let wall = Wallpaper { width: 4, height: 4, rgba: (0..64).map(|i| i * 4).collect() };
    let bg = render_wall(&wall, Fit::Cover, [0, 0, 0, 255], 150, 9).unwrap();
    let bodies = [
        "plot(x, y, 1, 0.7, 0.3, smoothstep(0.3, 0.8, fbm2(x * 0.13 - 9 + t, y * 0.2 - 3, 4)))",
        "plot(x, y, 1, 1, 1, fbm2(x * 3000000, y, 8))",
        "plot(x, y, 1, 1, 1, fbm2(x / (x - 40), y, 3))",
        "plot(x, y, 1, 1, 1, fbm2(x * 0.1, y * 0.1, x / 20))",
        "plot(x, y, 1, 1, 1, fbm2(x * 0.1, y * 0.1, 1 / 0))",
        "plot(x % 50, y, x / w, y / h, 1, 0.4)",
        "plot(x, y, bg_r(x, y), bg_g(x, y), tex_b(\"g\", x / w, y / h), 0.8)",
        "let v = sin(x) * param(\"p\") - (x < 70) + !(x % 3)\n plot(x, y, v, 0.2, tex_w(\"g\") / 4, 0.9)",
        "disc(x, y, 1.5, 0.2, noise1(x), hash2(x, y), 0.3)",
        "if x > 40 && y < 5 || x % 7 == 0 {\n plot(x, y, 1, 0, 0, 0.5)\n } else {\n if x < 20 { continue }\n plot(x, y, 0, 1, 0, 0.5)\n }",
        "let v = 1 + (x > 9 && y > 2) * 2 + pick(x, y)\n plot(x, y, v / 8, pick(y, x), glow(x * 0.1), 0.7)",
        "var n = 0\n for i in 0..5 {\n if i > x % 4 { break }\n n = n + noise1(x + i) * i\n }\n plot(x, y, n, 0, 1, 0.6)",
        "var z = x / 90\n var i = 0\n while i < 30 && z < 2 {\n z = z * z + 0.3\n i = i + 1\n }\n plot(x, y, i / 30, z, 0, 1)",
        "plot(x + 1, y, 1, 0, 0, 0.5)\n for i in 0..3 {\n plot(x + i * 2, y, 0, 1, i / 3, 0.4)\n }",
        "dot(x, y)\n dot(x + 2, y)",
        // The bounds of the inner loop vary, so only that loop runs in batches.
        "for i in 0..x / 6 {\n plot(x + i, y, i / 12, 0, 1, 0.1)\n }",
        "if x == 90 { break }\n plot(x, y, 1, 1, 0, 1)",
        // Values carried between iterations and several drawing calls stay scalar.
        "last = last * 0.9 + 0.01\n plot(x, y, 1, 1, 1, last)",
        "plot(x + 1, y, 1, 0, 0, 0.5)\n plot(x, y, 0, 1, 0, 0.5)",
    ];
    for body in bodies {
        for range in ["0..w", "0.3..w - 0.2", "3..7", "-5..200"] {
            let src = format!(
                "{HELPERS}\nfn frame(t, w, h) {{\n var last = 0\n for y in 0..h {{\n for x in {range} {{\n {body}\n }}\n \
                 plot(0, y, last, 0, 0, 0.5)\n }}\n}}"
            );
            let p = compile_res(&src, &["g".into()], &["p".into()]);
            let refused = body.contains("last = last") || body.contains("{ break }\n plot");
            assert!(refused || !p.functions[p.entry].loops.is_empty(), "{body} over {range}");
            let reference = scalar(&p);
            let run = |p: &Program, max_steps| {
                let tex = std::slice::from_ref(&tex);
                p.run_frame(150, 9, 0.4, Some(&bg), tex, &[0.7], max_steps).map(|c| c.data).map_err(|e| e.to_string())
            };
            let same = run(&p, 1_000_000).unwrap() == run(&reference, 1_000_000).unwrap();
            assert!(same, "{body} over {range}");
            // The smallest budget that is enough, and the error just below it.
            let (mut low, mut high) = (0, 1_000_000);
            while high - low > 1 {
                let mid = (low + high) / 2;
                if run(&reference, mid).is_ok() {
                    high = mid
                } else {
                    low = mid
                }
            }
            assert!(run(&p, high).is_ok(), "{body} over {range}");
            assert_eq!(run(&p, low), run(&reference, low), "{body} over {range}");
        }
    }
}

#[test]
fn batched_loops_keep_the_step_budget() {
    let p = compile("fn frame(t, w, h) {\n for x in 0..w {\n  plot(x, 0, 1, 1, 1, 1)\n }\n}");
    // 13 per iteration, 4 to set up the loop, 2 to return.
    let steps = 13 * 100 + 4 + 2;
    assert!(p.run_frame(100, 1, 0.0, None, &[], &[], steps).is_ok());
    assert!(p.run_frame(100, 1, 0.0, None, &[], &[], steps - 1).is_err());
    assert!(p.run_frame(100, 1, 0.0, None, &[], &[], 13 * 70).unwrap_err().to_string().contains("step budget"));
}
