# kaze guide: writing packs and kaze

[日本語](kaze-guide_jp.md)

This is the user guide for making Okibi `.okb` packs. It covers every `theme.toml` field, the grammar and builtin functions of the kaze language, how to write still wallpapers, kaze wallpaper programs and effects, the CLI, and the validation rules. For the background to the design, see `docs/design.md`.

---

## 1. Quick start

An example working directory:

```text
mytheme/
├── theme.toml
├── wallpaper.png          # still wallpaper (png / jpeg / webp)
├── textures/
│   └── glow.png           # optional texture
└── effects/
    └── lantern.kaze       # optional effect
```

`theme.toml`:

```toml
format = 1
name = "mytheme"
version = "1.0"

[wallpaper]
file = "wallpaper.png"
fit = "cover"
backdrop = "#101014"

[[texture]]
name = "glow"
file = "textures/glow.png"

[[effect]]
name = "lantern"
source = "effects/lantern.kaze"
anchor = "bottom-right"
margin = [48, 48]
size = [480, 270]
scale = 0.5
fps = 15

[effect.params]
speed = 0.5
```

`effects/lantern.kaze`:

```text
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    let speed = param("speed")
    let cx = w * 0.5 + sin(t * speed) * w * 0.25
    for y in 0..h {
        for x in 0..w {
            let u = x / w
            let v = y / h
            let d = length(u - cx / w, v - 0.5)
            let glow = smoothstep(0.45, 0.05, d)
            plot(x, y, 1.0, 0.72, 0.35, glow * 0.45)
        }
    }
}
```

Commands (run from the project root):

```bash
# Make a pack (also validates it and compiles the kaze code)
nix develop --command cargo run --release -- pack path/to/mytheme -o mytheme.okb

# Validate and show the compile results
nix develop --command cargo run --release -- check mytheme.okb

# Render one frame of an effect to a PNG
nix develop --command cargo run --release -- render mytheme.okb \
  --effect lantern --size 480x270 --t 0.5 -o frame.png

# Run it for real (needs Wayland / Hyprland)
nix develop --command cargo run --release -- run --pack mytheme.okb
```

Without `-o`, `pack` writes to `<dir>.okb` (for example, `examples/flow` → `examples/flow.okb`).

---

## 2. How packs (`.okb`) work

- A pack is a single file: a **POSIX tar compressed with zstd (level 19)**.
- It is read in memory and never unpacked to disk.
- `theme.toml` is required. Other files are referenced from `theme.toml` by relative path.
- `okibi pack`, `okibi check` and `okibi run` all go through the same validation.
- Only the playback cache for animated wallpapers is written to disk, at `~/.cache/okibi/wall-v1-*.bin` (it is not an unpacked pack, and it is regenerated next time if deleted).

### 2.1 Validation limits

| Item | Limit |
| --- | --- |
| Compressed file | 64 MiB |
| Unpacked | 512 MiB |
| tar entries | 256 |
| Single file | 64 MiB |
| Paths | Relative only, no `..`, regular files only, UTF-8 |
| Images | Up to 16384 px per side, up to 256 MiB decoded |
| Effects | Up to 16, source up to 64 KiB each |
| Wallpaper program | Source up to 64 KiB, 1 to 30 fps, up to 600 frames, frames × canvas pixels up to 4K (3840×2160) × 600 frames, compressed deltas up to 1 GiB |
| `format` | `1` only |
| `max_steps` | 1 to 16,000,000 (default 4,000,000) |

Images can be PNG, JPEG or WebP (still). There is no decoder for animated WebP / GIF. Write animated wallpapers as kaze wallpaper programs.

---

## 3. `theme.toml` reference

### 3.1 Top level

```toml
format = 1            # required; only 1
name = "kumiko"       # required; must not be empty
version = "1.0"       # optional (default: empty string)
```

### 3.2 `[wallpaper]`

A wallpaper is either a **still image, `file`**, or a **kaze program, `program`**. Specifying both, or neither, is an error.

#### Still wallpaper

```toml
[wallpaper]
file = "wallpaper.png"   # required; png / jpeg / still webp
fit = "cover"            # cover | contain | center | tile (default cover)
backdrop = "#101014"     # margin color for contain / center (default #000000)
```

- With `file`, you cannot specify `size` / `fps` / `duration` / `max_steps` / `params` (error).
- `fit`:
  - `cover`: scale to cover the output and crop the overflow around the center
  - `contain`: scale to fit entirely inside and fill the margins with `backdrop`
  - `center`: place at original size in the center and crop the overflow
  - `tile`: repeat at original size as tiles
- `backdrop` is `#RRGGBB` or `#RRGGBBAA`.

#### kaze wallpaper program (animated)

```toml
[wallpaper]
program = "wallpaper.kaze" # kaze source; the entry point is frame(t, w, h)
size = [480, 270]          # optional; kaze canvas size (internal resolution)
fit = "cover"              # cover | contain | center | tile
backdrop = "#101014"
fps = 30                   # optional; 1 to 30 (default 30)
duration = 10.0            # optional; seconds per loop (default 10.0)
max_steps = 16000000       # optional; default 4,000,000, maximum 16,000,000

[wallpaper.params]
speed = 0.5
```

- The number of frames is `round(duration * fps)`, in the range 1 to 600. Playback always loops (forever).
- `size` is the `w`, `h` passed to kaze. If omitted, the pixel size of the output buffer is passed.
- With **cover and `size`**, frames are delta-cached at the internal resolution and scaled up to the whole output by `wp_viewporter` (the lightest path). Otherwise, frames are prepared with fit and Lanczos3 scaling at the output's pixel size.
- Each frame is drawn with `t = n / fps` (n = 0..frames-1). For a smooth loop, use expressions that are periodic in `t` (such as `sin` / `cos` of `TAU * t / duration`).
- Drawing is composited over `backdrop`. If you draw without `clear`, the uncovered area shows `backdrop`.
- The first run generates the frames and writes the delta cache (`~/.cache/okibi/wall-v1-<hash>.bin`). Later starts only read the cache.
- It is an error if `duration * fps` exceeds 600, or if the total pixel count of `size` (`size.w * size.h * frames`) exceeds 4K (3840×2160) × 600 frames. If the compressed deltas exceed 1 GiB, preparation also fails partway through. For heavy wallpapers, lower `size`, `fps` or `duration`.
- Compile errors in the program and runtime errors in `frame` (such as exceeding the budget) are reported with `file:line:column`.
- In a wallpaper program, `w`, `h` are the canvas size and `t` is in seconds (`n / fps`). `bg_*` returns 0 because there is no background.
- The wallpaper array read by `bg_*` in effects stays at the first frame during the animation.

### 3.3 `[[texture]]`

```toml
[[texture]]
name = "glow"
file = "textures/glow.png"
```

- The name must be non-empty and unique. Refer to it from kaze with `tex_r("glow", u, v)` and so on.
- You can specify more than one. Images are validated against the same limits as wallpapers.

### 3.4 `[[effect]]`

```toml
[[effect]]
name = "lantern"           # ASCII letters, digits, - and _; up to 64 characters; unique
source = "effects/lantern.kaze"
anchor = "bottom-right"    # 1 or 2 of top / bottom / left / right (joined with -)
margin = [48, 48]          # [horizontal, vertical] in logical px (default [0, 0])
size = [480, 270]          # logical px of the layer (required; 0 not allowed)
scale = 0.5                # internal resolution factor, 0.25 to 1.0 (default 1.0)
fps = 15                   # 1 to 60 (default 15); capped at 15 fps at runtime
max_steps = 4000000        # optional; default 4,000,000, maximum 16,000,000

[effect.params]
speed = 0.5
```

- `anchor` is one of `top`, `bottom`, `left`, `right`, or a combination of two perpendicular ones (`bottom-right`, `top-left`, etc.). Three or more directions, a repeated direction, and opposite directions such as `top-bottom` are errors. With only one direction, layer-shell centers the layer on the unspecified axis.
- `margin` is the distance from the edge of the output (logical px). The horizontal value applies only to the anchored left/right side, and the vertical value only to the anchored top/bottom side.
- The buffer's pixel size is `round(logical × output scale × scale)`. If it differs from the logical size, `wp_viewporter` displays it at the logical size.
- `fps` is limited to the smaller of `max_fps` in the config (default 15) and 15.
- `[effect.params]` is a TOML table that belongs to the preceding `[[effect]]`. Values are f32. Read them in kaze with `param("speed")`. Using an undefined name in `param` is a compile error.
- A compile or runtime error in an effect stops only that effect. The wallpaper and the other effects continue. `pack` fails if there is a compile error; `check` shows the results for all effects.

### 3.5 Config file (`~/.config/okibi/config.toml`)

```toml
theme = "kumiko"       # a name means ~/.local/share/okibi/themes/kumiko.okb; a path means that file
max_fps = 15

[outputs."DP-1"]
theme = "kumiko-small"
```

- Precedence: `--pack` > `[outputs."<output name>"].theme` > `theme`.
- `SIGUSR1` reloads the config and the pack (animations and effects go back to t = 0).

---

## 4. The kaze language

Every number is an **f32**. Booleans are `0` / `1`, and anything other than `0` is true. Strings can only be used for resource names (texture names and parameter names).

### 4.1 Comments and top level

```text
// line comment (to the end of the line)

const TAU = 6.2831853
const HALF_TAU = TAU / 2

fn frame(t, w, h) {
    ...
}
```

- The top level contains only `const NAME = expression` and `fn name(...) { ... }`.
- A `const` is a numeric expression evaluated at compile time. It can use numbers, other consts and pure builtins (math and noise). It cannot use strings, local variables or canvas functions.
- **The entry function `fn frame(t, w, h)` is required** (3 arguments).
- Up to 64 functions, including `frame`. You cannot define a function with the same name as a builtin.
- Recursion is forbidden (the call graph is checked at compile time). The maximum call depth is 32.
- Up to 64 local variables per function (including arguments).
- A function returns a value with `return expression`. If it reaches the end, it returns 0.
- The `;` after a statement is optional.

### 4.2 Statements

```text
let x = 1          // immutable variable; reassigning is a compile error
var y = 2          // mutable variable
y = y + 1          // assignment

if y > 2 {
    ...
} else if y == 2 {
    ...
} else {
    ...
}

while y < 10 {
    y = y + 1
}

for i in 0..10 {   // i = 0, 1, ..., 9 (from a, up to but not including b)
    if i == 3 {
        continue
    }
    if i == 7 {
        break
    }
}

return y
```

- Conditions of `if` / `while` do not need parentheses (`if (x > 0) { ... }` also works).
- Blocks `{ ... }` are required. A variable declared in a block is not visible outside it.
- Declaring the same variable name twice in one scope is an error. Shadowing in an inner block is allowed.
- `break` / `continue` are valid only inside a loop.
- `for i in a..b` counts up by 1 from `a` to just below `b`. `i` is the loop variable and can be assigned to inside the loop.
- Expression statements without an operator (such as `plot(...)`) are also allowed.

### 4.3 Expressions and operators

- Arithmetic: `+ - * / %`
  - `%` is the floored remainder (`-1 % 3 == 2`). `mod(a, b)` is the same.
  - There is no `^`. Use `pow(a, b)` for powers.
- Comparison: `== != < <= > >=` (result is 0 / 1)
- Logic: `&& || !` (short-circuiting; result is 0 / 1)
- Unary: `-x`, `!x`
- Precedence: unary > `* / %` > `+ -` > comparison > `== !=` > `&&` > `||`. Group with parentheses.
- Division by zero, `sqrt(-1)` and the like follow f32 rules (NaN / Inf, etc.). They are not errors. NaN passed as a color is treated as 0.
- Function calls are `name(arg1, arg2, ...)`. The number of arguments to a builtin is checked at compile time.

### 4.4 Builtin functions

#### Math

| Function | Description |
| --- | --- |
| `abs(x)` `floor(x)` `ceil(x)` `round(x)` `fract(x)` | Absolute value, round down, round up, round to nearest (`floor(x + 0.5)`), fractional part |
| `sqrt(x)` `pow(a, b)` `exp(x)` `log(x)` `log2(x)` | Square root, power, exponential, natural logarithm, base-2 logarithm |
| `sin(x)` `cos(x)` `tan(x)` `atan(x)` `atan2(y, x)` | Trigonometric functions (radians) |
| `min(a, b)` `max(a, b)` `clamp(x, lo, hi)` | Minimum, maximum, limit to a range |
| `mix(a, b, t)` | `a + (b - a) * t` |
| `step(edge, x)` | 0 if `x < edge`, otherwise 1 |
| `smoothstep(e0, e1, x)` | Smoothly interpolates 0→1 as `x` goes over `e0..e1` |
| `sign(x)` | `-1` / `0` / `1` |
| `mod(a, b)` | Floored remainder |
| `hypot(a, b)` `length(a, b)` | `sqrt(a*a + b*b)` |

#### Noise (the values are part of the specification; a change that alters the output must update the tests too)

| Function | Description |
| --- | --- |
| `hash1(n)` | Maps the top 24 bits of a 32-bit hash of `n`, converted to an integer, to 0..1 |
| `hash2(x, y)` | Two-argument hash |
| `noise1(x)` | 1D lattice noise (smoothstep interpolation) |
| `noise2(x, y)` | 2D lattice noise (smoothstep interpolation between 4 lattice points) |
| `fbm2(x, y, oct)` | Layers `noise2` `oct` times with frequency factor 2 and amplitude factor 0.5. `oct` is rounded and clamped to 1 to 8, and the result is normalized by the sum of the amplitudes |

#### Canvas

Colors are `r, g, b, a`, each 0..1 (straight alpha). Internally the canvas is premultiplied ARGB, and drawing is source-over.

| Function | Description |
| --- | --- |
| `clear(r, g, b, a)` | Replaces the whole canvas with the color (`clear(0,0,0,0)` for transparent) |
| `plot(x, y, r, g, b, a)` | Draws the pixel `(floor(x), floor(y))`. Anything outside the canvas is discarded |
| `rect(x0, y0, x1, y1, r, g, b, a)` | Rectangle. `x1, y1` are exclusive |
| `disc(cx, cy, rad, r, g, b, a)` | Circle. The edge has 1 pixel of antialiasing |
| `line(x0, y0, x1, y1, width, r, g, b, a)` | Line segment. `width` is the thickness; the edge has 1 pixel of antialiasing |

These have no meaningful return value; they return `0`.

#### Wallpaper

| Function | Description |
| --- | --- |
| `bg_r(x, y)` `bg_g(x, y)` `bg_b(x, y)` | Returns R/G/B of the wallpaper pixel `(floor(x), floor(y))` as 0..1. Out of range is 0. Coordinates are the output's pixel coordinates. Always 0 in a kaze wallpaper program |

#### Textures

These refer to a PNG named in `[[texture]]`. `u, v` are 0..1, with bilinear interpolation and clamped edges.

| Function | Description |
| --- | --- |
| `tex_r("name", u, v)` `tex_g("name", u, v)` `tex_b("name", u, v)` `tex_a("name", u, v)` | Returns each channel as 0..1 |
| `tex_w("name")` `tex_h("name")` | Width and height of the texture (in pixels, f32) |

#### Parameters

| Function | Description |
| --- | --- |
| `param("name")` | Returns the value from `[effect.params]` or `[wallpaper.params]`. An unknown name is a compile error |

### 4.5 Errors and budget

- Compile and runtime errors go to stderr as `file:line:column: message`.
- The number of instructions per frame is cut off at `max_steps` (default 4,000,000, maximum 16,000,000). A frame that exceeds it fails.
- For heavy loops, raise `max_steps`, or reconsider the internal resolution (`scale` for effects, `size` for wallpapers), the fps and the expressions.
- Pixel loops run several times faster if the body of `for x in 0..w` does not assign variables declared outside it, does not leave that loop with `break` or `return`, and uses only constant ranges of at most 64 iterations for inner `for` loops. `if`, `continue`, `while` and your own functions are fine.
- An effect error does not bring down the process. Only that effect stops; the wallpaper and the other effects remain.
- An error in a wallpaper program makes `pack` / `check` fail. At runtime, the error is logged and the wallpaper is not shown on that output.

---

## 5. Examples

### 5.1 Still wallpaper + effects

There is a complete sample in `examples/kumiko/`.

- `examples/kumiko/theme.toml`
- `examples/kumiko/effects/lantern.kaze`: a band of light drifting slowly with `fbm2`
- `examples/kumiko/effects/pulse.kaze`: a pulsing light made with a texture and `disc` / `line`

### 5.2 kaze wallpaper program

There is a complete sample in `examples/flow/`. It draws a quiet lattice with `line` and moves lights made with `disc` periodically in `t`.

```text
// flow.kaze
const TAU = 6.2831853
const DURATION = 10.0

fn frame(t, w, h) {
    clear(0.035, 0.045, 0.075, 1)

    let nx = 12
    for i in 1..nx {
        let x = i * w / nx
        line(x, 0, x, h, 2.0, 0.16, 0.20, 0.28, 0.35)
    }
    let ny = 7
    for j in 1..ny {
        let y = j * h / ny
        line(0, y, w, y, 2.0, 0.16, 0.20, 0.28, 0.35)
    }

    let ph = t * TAU / DURATION
    for k in 0..3 {
        let ang = ph + k * TAU / 3.0
        let cx = w * 0.5 + cos(ang) * w * 0.33
        let cy = h * 0.5 + sin(ang * 2.0) * h * 0.26
        let pulse = 0.88 + 0.12 * sin(ph * 2.0 + k)
        let r = h * 0.13 * pulse
        disc(cx, cy, r, 1.0, 0.72, 0.35, 0.07)
        disc(cx, cy, r * 0.68, 1.0, 0.72, 0.35, 0.10)
        disc(cx, cy, r * 0.38, 1.0, 0.80, 0.48, 0.18)
    }
}
```

`examples/flow/theme.toml`:

```toml
format = 1
name = "flow"
version = "1.0"

[wallpaper]
program = "wallpaper.kaze"
size = [480, 270]
fit = "cover"
backdrop = "#101014"
fps = 30
duration = 10
max_steps = 16000000
```

Drawing a wallpaper uses more budget than a still image, so you may get `step budget exceeded` unless you raise `max_steps`.

### 5.3 Tips for power efficiency

- Keep the moving area small. During playback a kaze wallpaper applies only the differences between frames, so **parts that stand still cost practically nothing**. The lightest approach is to draw a static background or lattice and move only small lights or lines on top of it.
- Make `size` smaller than the output resolution (for example 480×270). With `cover` it is scaled up by `wp_viewporter`, which greatly reduces drawing, deltas, cache and transfer.
- Even on a 4K output, soft lights and gradients are lightest when scaled up from a small `size`. The load on the compositing GPU barely changes with the internal resolution; what goes down is CPU and transfer. Use `size = [3840, 2160]` only when you want thin lines or text outlines to be sharp to the pixel (for `examples/flow`, playback CPU is about 4 times higher and about 49 times as many pixels are transferred).
- The `max_steps` maximum is 16,000,000 even at 4K, so looping over every 4K pixel with `for` exceeds the budget. At 4K, draw with `line` / `disc` / `rect`, and do per-pixel computation at a small `size`.
- Reduce the number of iterations and the fps (wallpapers are capped at 30 fps, effects at 15 fps).
- When in doubt, measure the time for one frame with `render --time`. On a real machine, check with `top -p $(pgrep okibi)` or `ps -p $(pgrep -x okibi) -o pcpu,rss`.

---

## 6. CLI reference

| Command | Description |
| --- | --- |
| `okibi run [--pack <file.okb>]` | Runs as a Wayland daemon. Without `--pack`, uses the theme from the config |
| `okibi pack <dir> [-o <out.okb>]` | Validates an asset directory, compiles the kaze code and writes a `.okb`. Without `-o`, writes `<dir>.okb` |
| `okibi check <file.okb>` | Validates a pack and shows the compile results for the wallpaper and the effects |
| `okibi render <file.okb> [--effect <name>] --size WxH --t <seconds> -o <out.png> [--time]` | Renders one frame to a PNG without Wayland. Without `--effect`, renders the wallpaper. `--time` prints the drawing time to stderr |
| `okibi --version` | Shows the version |

Signals during `run`:

- `SIGUSR1`: reload the config and the pack (the frame number goes back to 0)
- `SIGTERM` / `SIGINT`: quit

---

## 7. Troubleshooting

| Symptom | What to check |
| --- | --- |
| `invalid pack: ...` | The pack exceeds a limit, `format != 1`, an invalid path, or a missing referenced file |
| `file:line:column: unknown texture 'x'` | Whether there is a `[[texture]] name = "x"`, and whether the first argument of `tex_r("x", ...)` is a string |
| `file:line:column: unknown parameter 'x'` | Whether `x` is in the `params` table of that effect or wallpaper |
| `file:line:column: step budget exceeded` | The loop is heavy. Raise `max_steps`, or lower `scale` / `size` / fps |
| `file:line:column: recursive call ...` | Remove the recursive function call |
| An effect does not appear | Check for compile errors with `check`. Runtime errors go to stderr |
| The wallpaper is black or does not appear | Check the wallpaper program with `okibi check` and `render` (without `--effect`). A background layer is created per output |
| High CPU | Lower `size`, make more of the picture static to shrink the deltas, or lower the fps. If you delete the cache, generation runs once on the next start |
| Stale cache | Delete it with `rm -f ~/.cache/okibi/wall-v1-*.bin`; it is regenerated next time |
| `wp_viewporter` / `zwlr_layer_shell_v1` is missing | Run on a compositor that supports wlr-layer-shell, such as Hyprland |

---

## 8. Reference files

- `docs/design.md`: overall design, performance measurements, plans for v2 and later
- `examples/kumiko/`: still wallpaper, texture, two kinds of effects
- `examples/flow/`: sample kaze wallpaper program
- `tests/kaze.rs`, `tests/cli.rs`: expected values for the language specification, the CLI and rendering (part of the specification)
