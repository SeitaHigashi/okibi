# Okibi (熾火) design document

[日本語](design_jp.md)

A native Wayland app that draws the Hyprland wallpaper (a still image) and small effects layered on top of it. Design date: 2026-12-25.

## 1. Goals and scope

- A single Rust binary draws both the full-screen wallpaper and the small rectangular effects. For the wallpaper alone, it is a replacement for awww-daemon.
- The wallpaper, effects, textures and settings come in a single zstd-compressed pack file (`.okb`). It is unpacked in memory and never written to disk.
- Effects are written in kaze, a custom language. It is compiled and run as bytecode.
- The target is Wayland's wlr-layer-shell (checked on Hyprland 0.57), on x86_64 Linux. No GPU; software rendering into wl_shm.
- Animated wallpapers are written as kaze wallpaper programs (`[wallpaper] program = ...`). Frames at the internal resolution are delta-cached in advance, and playback only applies deltas and commits (lower power than awww's animation playback). There is no decoder for animated WebP/GIF.

Out of scope (v1): receiving input, other UI such as bars, X11, wallpaper slideshows, fractional output scales, GPU rendering. Video wallpapers (mp4, etc.) are also out of scope.

## 2. Overview

~~~text
             .okb (tar + zstd)                   Wayland
   +----------------------------+          +-----------------------------+
   | theme.toml                 |          | wl_compositor, wl_shm       |
   | wallpaper.webp             |--read--->| zwlr_layer_shell_v1         |
   | effects/*.kaze             | validate | wl_output, xdg-output       |
   | textures/*.png             | run      | wp_viewporter               |
   +----------------------------+          |                             |
                                           | background: okibi-bg        |
                                           | bottom:     okibi-fx-<name> |
                                           +-----------------------------+
~~~

- One process, one thread. Wayland events and timers run on calloop (smithay-client-toolkit's calloop integration).
- Startup: read and validate the pack → decode the wallpaper and scale it for each output → create layers for each output → commit the wallpaper once.
- A still wallpaper is not touched until an output or the theme changes. For a kaze wallpaper program, the first run generates the frame sequence at the internal resolution and caches the deltas on disk (`~/.cache/okibi/wall-v1-*.bin`); a dedicated timer then applies only the delta to the buffer for each frame and commits. With cover, the shm buffer at the internal resolution is scaled up to the whole output by wp_viewporter, which keeps CPU, memory and transfer small.
- Effects are drawn and committed on a timer (up to 15 fps).
- Exit: SIGTERM / SIGINT. SIGUSR1 reloads the pack and the config.

## 3. Wayland layers

| Role | layer | namespace | Size | Buffer | When it commits |
| --- | --- | --- | --- | --- | --- |
| Wallpaper (still) | background | `okibi-bg` | Anchored on 4 sides, size 0 (the configured size = the whole output) | XRGB8888 | Startup, output change, theme change |
| Wallpaper (kaze program) | background | `okibi-bg` | Same (for cover, an internal-resolution buffer scaled up by the viewporter) | XRGB8888 (one buffer) | Every frame (delta applied) |
| Effect | bottom | `okibi-fx-<name>` | Anchored in 1 or 2 directions + margin; size is the logical px in theme.toml | ARGB8888 premultiplied | Per fps |

Rules:

- `exclusive_zone = -1` (measure from the edge of the output, ignoring other exclusive zones). Use margin to move away from places that should not overlap a bar.
- keyboard_interactivity = None. The wl_surface input region is empty, so clicks pass through.
- Two shm buffers per layer, returned by wl_buffer.release. If none is free, that frame is dropped (no queue builds up).
- Exception: a kaze wallpaper program's layer has only one shm buffer (confirmed on a real machine that Hyprland returns release before the next frame; if it is not returned, that frame is dropped).
- When a kaze wallpaper program has `size` and `fit = cover`, the buffer stays at the internal resolution, and wp_viewporter crops around the center with its source rectangle and scales up to the logical size. Otherwise, frames scaled to the output's pixel size are prepared.
- Every commit specifies the whole layer rectangle with `damage_buffer`.
- Only integer wl_output scales are supported. Buffer = logical × scale × the effect's scale. When the buffer's pixel size differs from the logical size, wp_viewporter sets the destination size (logical). This is used to lower the internal resolution with scale < 1; fractional scale support is also left to v2 on this basis.
- Each output has its own set of surfaces. The output name is the xdg-output name (e.g. DP-1) and is used for per-output overrides in the config.

Reasons:

- Hyprland 0.57 damages the layer's whole rectangle on every commit to that layer (`CLayerSurface::onCommit`). Sending fine-grained partial damage does not reduce it. So moving parts are confined to small layers. 480×270 is 1/16 of 1920×1080.
- The effect layer itself commits a single transparent pixel, stretched to the logical size, only once; the moving picture is drawn on its child desync subsurface. If wl_subcompositor is not available, it draws directly on the layer.
- Putting effects on the same background layer as the wallpaper makes the stacking order within that layer hard to predict. Separating them into bottom keeps them always above the wallpaper and below tiled windows.
- Do not apply a `blur` layerrule to the layers (remove it if there is one).

## 4. The `.okb` pack

- A single file: a POSIX tar compressed with zstd (default level 19). The extension is `.okb`.
- The wallpaper is already in a compressed format (webp / png / jpeg), textures are png, and effect sources are compressed inside zstd. Users never unpack anything by hand.

### 4.1 Contents

~~~text
theme.toml
wallpaper.webp
effects/lantern.kaze
textures/glow.png
~~~

### 4.2 theme.toml

~~~toml
format = 1
name = "kumiko"
version = "1.0"

[wallpaper]
file = "wallpaper.webp"
fit = "cover"              # cover | contain | center | tile
backdrop = "#101014"       # margin color for contain / center

[[texture]]
name = "glow"
file = "textures/glow.png"

[[effect]]
name = "lantern"
source = "effects/lantern.kaze"
anchor = "bottom-right"    # top / bottom / left / right / a combination
margin = [48, 48]          # logical px from the edge of the output
size = [480, 270]          # logical px of the layer
scale = 0.5                # internal resolution factor (0.25 to 1); below 1, scaled up by wp_viewporter
fps = 15                   # 1 to 60 (never exceeds max_fps in the config)
max_steps = 4000000        # instruction limit per frame (optional; default 4,000,000, maximum 16,000,000)

[effect.params]
speed = 0.5
~~~

To use a kaze wallpaper program, write `program` instead of `file`:

~~~toml
[wallpaper]
program = "wallpaper.kaze"
size = [480, 270]          # kaze canvas (internal resolution); if omitted, same as the output buffer
fit = "cover"              # cover is scaled up by the viewporter; others are scaled to the output size
backdrop = "#101014"
fps = 30                   # 1 to 30 (default 30)
duration = 10.0            # seconds per loop (default 10); frames = round(duration * fps)
max_steps = 16000000       # optional; default 4,000,000, maximum 16,000,000

[wallpaper.params]
speed = 0.5
~~~

### 4.3 Validation (treated as untrusted input)

A pack is checked against the following limits before use. If it exceeds any, the whole pack is rejected, the reason goes to stderr, and the program exits.

| Item | Limit |
| --- | --- |
| Compressed file | 64 MiB |
| Unpacked | 512 MiB |
| tar entries | 256 |
| Single file | 64 MiB |
| Paths | Relative only, no `..`, regular files only |
| Images | Up to 16384 px per side, up to 256 MiB decoded |
| Effects | Up to 16, source up to 64 KiB each |
| kaze wallpaper program | Source up to 64 KiB, 1 to 30 fps, up to 600 frames, frames × canvas pixels up to 3840×2160×600 (about 4.98e9), compressed deltas up to 1 GiB |

- Anything other than `format = 1` is rejected.
- The tar is read in memory and entries are looked up by name. There is no code that unpacks to disk.
- `okibi pack` and `okibi check` go through the same validation.

## 5. The effect language kaze

### 5.1 Why a custom language

| Candidate | Advantages | Drawbacks |
| --- | --- | --- |
| Lua (mlua) | Proven, plenty of material | Slow when looping pixel by pixel. Large surface: strings, tables, etc. Bundles and builds C |
| Rhai | Pure Rust, easy to embed | Dynamic typing makes per-pixel loops slow. Heavy dependencies |
| WGSL (wgpu) | Fast on the GPU | The Vulkan stack is heavy. Does not fit the software rendering policy |
| Custom (kaze) | One value type, f32; fast with a bytecode VM; always stops thanks to the budget. Deterministic, no dependencies | Has to be implemented |

Decision: the custom language kaze. All numbers are f32, statements are procedural, and execution counts every instruction and cuts off at the budget.

### 5.2 Execution model

- Entry point: `fn frame(t, w, h)`. It is called with fresh state every frame. No variable carries over between frames (the output depends only on the arguments and resources).
- `t`: seconds since loading. It is computed from the frame number n as `t = n / fps` (so jitter in arrival times does not get in). Reloading resets it to 0.
- `w`, `h`: the pixel size of this layer's buffer.
- Resources passed by the host: the canvas, the wallpaper scaled to the output, textures, parameters.
- Instruction limit: `max_steps` (default 4,000,000 per frame). If exceeded, the frame is cut off with an error.
- `for` loops run 64 iterations at a time where possible (`src/kaze/batch.rs`). The compiler turns the loop body into register code with user functions inlined, and masks the iterations that take another branch. Drawing calls are applied in iteration order, so the pixels and the `max_steps` count are identical to running one iteration at a time. A loop stays on the scalar VM if its body assigns a variable declared outside the loop, leaves the loop with `break` or `return`, or contains a `for` whose bounds are not constants at most 64 apart.
- Recursion is forbidden (detected from the call graph at compile time). Limits: call depth 32, 64 functions, 64 local variables per function.
- Errors (compile time and runtime) go to stderr as `file:line:column: message`. Only that effect stops; the wallpaper and the other effects continue.

### 5.3 Grammar (v1)

- Comments are `//` (to the end of the line).
- The only values are numbers (f32). Booleans are 0 / 1, and anything other than 0 is true.
- Strings can only be used for resource names: `tex("glow")`, `param("speed")`. They are turned into indices at compile time.
- Top level: `const NAME = numeric expression`, `fn name(a, b) { ... }`.
- Statements: `let x = e` (immutable), `var x = e` (mutable), assignment, `if / else`, `while`, `for i in a..b` (from a, up to but not including b), `break`, `continue`, `return e`, expression statements.
- Expressions: arithmetic `+ - * / %` (`%` is the floored remainder; positive even for negative numbers), comparison, `&& || !`, function calls, parentheses. There is no `^`; use `pow(a, b)`.
- There are no arrays, structs or closures. A const is a numeric expression only.

~~~text
// lantern.kaze — a slowly drifting band of light
fn frame(t, w, h) {
    clear(0, 0, 0, 0)
    for y in 0..h {
        for x in 0..w {
            let u = x / w
            let v = y / h
            let n = fbm2(u * 3 + t * 0.05, v * 3 - t * 0.02, 3)
            let glow = smoothstep(0.55, 0.9, n)
            plot(x, y, 1.0, 0.72, 0.35, glow * 0.45)
        }
    }
}
~~~

### 5.4 Builtin functions

| Category | Functions |
| --- | --- |
| Math | `abs floor ceil round fract sqrt pow exp log log2 sin cos tan atan atan2 min max clamp mix step smoothstep sign mod hypot length` |
| Noise | `hash1(n) hash2(x, y) noise1(x) noise2(x, y) fbm2(x, y, oct)` |
| Canvas | `clear(r,g,b,a)` `plot(x,y,r,g,b,a)` `rect(x0,y0,x1,y1,r,g,b,a)` `disc(cx,cy,rad,r,g,b,a)` `line(x0,y0,x1,y1,width,r,g,b,a)` |
| Wallpaper | `bg_r(x,y) bg_g(x,y) bg_b(x,y)` — pixel coordinates of the output. Out of range is 0 |
| Textures | `tex_r("name",u,v)` `tex_g` `tex_b` `tex_a` (u,v are 0..1, bilinear, edges clamped), `tex_w("name")` `tex_h("name")` |
| Parameters | `param("name")` |

- Colors r,g,b,a are each 0..1. The canvas is premultiplied alpha. `plot` and the others are source-over.
- Coordinates are f32. `plot` rounds down to integers and discards anything outside the canvas.
- x1, y1 of `rect` are exclusive. The edges of `disc` and `line` have 1 pixel of antialiasing (smoothed by distance).

### 5.5 Noise specification (do not change)

- `hash1` / `hash2`: convert the arguments to integer bits, apply a 32-bit mix (a set of xorshifts and multiplications), and map the top 24 bits to 0..1. There is no random number state.
- `noise2`: interpolates the hashes of 4 lattice points with smoothstep weights.
- `fbm2`: layers octaves. Frequency factor 2, amplitude factor 0.5, oct clamped to 1 to 8.
- The values are pinned as expected values in the tests. If you change them, update the tests too (it is a change that alters the output).

## 6. Rendering

### 6.1 Wallpaper

- Decoding: the image crate. webp (still) / png / jpeg.
- fit: `cover` (overflow cropped around the center), `contain` (margins are backdrop), `center` (original size, overflow cropped), `tile` (repeated).
- Scaling: fast_image_resize (Lanczos3). Once, only at startup and on output changes.
- One XRGB8888 buffer per output. The wallpaper layer's buffer and the array read by `bg_*` in effects are the same one. 8.3 MiB at 1920×1080.

### 6.1.1 kaze wallpaper programs

- `[wallpaper] program` holds a kaze `fn frame(t, w, h)`. The number of frames per loop is `round(duration * fps)` (1 to 600; fps is 1 to 30).
- On the first run, frames 0..frames-1 are drawn by the kaze VM (`t = n / fps`). The differences between frames become a run stream of "number of unchanged pixels to skip, run of changed pixels, the changed pixels", compressed per frame with zstd (level 3). The first frame is kept as one uncompressed copy. A frame depends only on its number, so preparation is split into contiguous ranges over up to 4 threads (the result does not depend on the thread count).
- If there is a `size` and `fit = cover`, frames are prepared at this internal resolution (no scaling). At playback, the shm buffer is at the internal resolution, and wp_viewporter crops around the center with `set_source` and scales up to the output's logical size with `set_destination`. This is the lightest path (showing 480×270 on 1920×1080 cuts pixels, transfer and deltas to 1/16).
- Without `size`, or with a `fit` other than cover, the original path is used: frames are prepared with fit and Lanczos3 scaling at the output's pixel size.
- The result is cached in `~/.cache/okibi/wall-v1-<hash>.bin` (the key includes the program source, textures, parameters, internal size, fps, frame count, output size, fit and backdrop). The cache is derived data for playback, not an unpacked pack. If the cache cannot be read or written, preparation is simply redone; startup does not fail.
- Playback applies the deltas in order up to the frame number to be shown, on a single shm buffer, then calls `damage_buffer` on the whole buffer and commits. The zstd decompression buffer is reused, only when needed. When the loop wraps around or frames are skipped, it starts over from the first frame as needed.
- The wallpaper array read by `bg_*` in effects stays at the first frame (if there are effects, the first frame scaled to the output size). It does not follow the animation.
- The damage rectangles for each frame are computed from the runs in the delta (the positions of changed pixels). A full-frame comparison happens only once, at the loop seam.
- Motion that has stopped and static parts have zero difference between frames, so playback CPU and the cache shrink. The knobs for power efficiency are a smaller moving area and lighter drawing.

### 6.2 Effects

- The buffer is `round(logical × output scale × effect scale)` pixels. The host calls `frame(t, w, h)` and attaches the drawn result as is.
- If it is byte-for-byte identical to the previous frame, it is not committed. An effect with a still picture makes 0 commits.
- Optional optimization: at load time, draw 2 frames with different t; if they match, treat the effect as time-independent and stop after the first one.

### 6.3 Time and timers

- One calloop timer at 15 Hz serves all effects, with `t = n / fps` for the frame number n. It is removed while no effect can draw, so a hidden okibi does not wake up.
- If it falls behind, frames are skipped to catch up (no backlog).
- On reload (SIGUSR1), n = 0.
- Every commit requests `wl_surface.frame`, and the next frame is not drawn until done comes back. While the compositor does not return done for an invisible surface, drawing stops. Hyprland 0.57.2 keeps returning done for a hidden layer itself, but not for its subsurfaces. So both kaze wallpapers and effects are drawn on desync subsurfaces, and both stop behind a full-screen window (they also stop on sway 1.12). When they become visible again, they catch up to the frame for the current time.
- Repeated layer-shell configures with the same size do not trigger a redraw.
- For kaze wallpaper programs, a single dedicated calloop timer is registered, and the time of the next frame boundary is scheduled with `TimeoutAction::ToInstant`. The timer is removed when there is no animation or the wallpaper is hidden.

## 7. Config

`~/.config/okibi/config.toml`:

~~~toml
# A name means ~/.local/share/okibi/themes/<name>.okb; a path means that file
theme = "kumiko"
max_fps = 15

[outputs."DP-1"]
theme = "kumiko-small"     # per-output override (optional)
~~~

- Precedence: `--pack` > `theme` in the config.
- SIGUSR1 reloads the config and the pack.

## 8. CLI

| Command | What it does |
| --- | --- |
| `okibi run [--pack <file.okb>]` | Runs as a daemon. The default is the theme in the config |
| `okibi pack <dir> [-o <out.okb>]` | Validates an asset directory and makes a `.okb` (also compiles the kaze code) |
| `okibi check <file.okb>` | Validates a pack, compiles the effects and prints the results |
| `okibi render <file.okb> [--effect <name>] --size 480x270 --t 1.5 -o f.png` | Renders one frame to a PNG without Wayland (for testing; without `--effect`, the wallpaper) |
| `okibi --version` | |

## 9. Performance

| State | Target | Measured (release, 2026-12-25) |
| --- | --- | --- |
| Still wallpaper only | 0 commits after the 1 commit at startup, CPU about 0% | 0 commits, CPU about 0% |
| Sample effect (480×270, scale 0.5 → internal 240×135, 15 fps) | 5% of one core or less | 3.7 ms/frame, about 6% in run (including pulse) |
| Processing one frame | Within 1/4 of the 15 fps slot (66 ms) | 3.7 ms (about 1/18 of the slot) |
| kaze wallpaper program (`examples/flow`, internal 480×270 → output 1920×1080, 30 fps, 300 frames, started from cache) | More power-efficient than awww (less CPU, memory and transfer) | CPU about 0.65% (awww measured about 3.90%), RSS about 7 MB (awww about 133 MB), cache 2.1 MB (awww 75 MB), startup 0.02 s |

- Rough costs: 2 to 3 ns per VM instruction, 50 to 100 ns per call of the builtin fbm2 (3 octaves). At 240×135 = 32,400 pixels, even one fbm2 per pixel is 2 to 3 ms/frame → 3 to 5% of one core at 15 fps.
- Batched loops (4-core cloud VM, headless sway at 4K, 2026-12-27; compare only the ratios): `examples/kumiko` went from 8.8% to about 1.9% of one core. An effect with `if`, a user function and an inner loop on every pixel went from 30.4% to 6.0%. The two figures come from separate runs. The per-instruction costs in the previous item are for the scalar VM.
- Measured (release, `okibi render examples/kumiko --effect lantern --size 240x135 --time`): 3.7 ms/frame. CPU in run is about 6%, slightly over the 5% target. The main costs are the Rust implementation of fbm2 and the VM's interpretation.
- kaze wallpaper measurements (on the same 1920×1080 output, compared with awww playing a 30 fps animated WebP (2560×1600)): okibi (`examples/flow`) used 6 ticks in 9.16 s (about 0.65%, 307 commits / 0 skips); awww used 39 ticks in 10.01 s (about 3.90%). okibi's cache is 2.1 MB (awww 75 MB) and its RSS about 7 MB (awww about 133 MB).
- The first preparation of a kaze wallpaper (`examples/flow`, 300 frames) takes 0.36 s; after that it starts from the cache in 0.02 s. It draws at the internal resolution and scales up with the viewporter, so there is no per-frame scaling to full resolution.
- 4K (`examples/flow` with `size = [3840, 2160]`, 300 frames, 4-core cloud VM, 2026-12-26):

  | Item | Before (only the limit raised) | After |
  | --- | --- | --- |
  | First preparation | About 22 s (extrapolated from 4.51 s for 60 frames) | 4.7 s |
  | Computing damage rectangles (every start) | About 5 s (extrapolated the same way) | 0.42 s |
  | Playback CPU (visible) | About 2.2% of one core | About 2.2% |
  | Playback CPU (behind a full-screen window) | About 2.2% | 0% |

  Playback was measured on headless sway (pixman). pixman does not return the buffer while it is being displayed, so a measurement build with only the wait for release removed was used.
- Checks on Hyprland 0.57.2 (QEMU VM, virtio-gpu, llvmpipe, 2026-12-26). These are not real GPU numbers, so look only at the ratios. Smoothness at 30 fps could not be confirmed because the VM is slow.
  - Behind a full-screen window: before the change, Hyprland kept compositing (about 230% across the VM's 4 cores); after it, both wallpaper commits and compositing are 0. It resumes when the window is closed.
  - The effects in `examples/kumiko` behave the same. Before moving to a subsurface, commits continued even while hidden (okibi about 57% and Hyprland about 79% in the VM); after the move there are 0 commits and the combined CPU is under 1%. The load while visible is unchanged.
  - Compositing CPU per frame (4K output, damage only): 2.7 to 2.9 s at internal 480×270, 2.4 s at 1920×1080, 2.3 s at 3840×2160. Runs vary by about 15%, and the internal resolution makes almost no difference. The cost of compositing is determined by the damaged area on screen.
  - Damaging the whole screen takes 12 to 13 s. Narrowing the damage saves about 80%.
  - Frames less than 960 wide use 8-pixel damage tiles (16 at or above that). Damage at 480×270 dropped from 14.1% to 11.8%, and compositing CPU dropped by about 14%, averaging two runs each.
- Internal resolution comparison (same environment, time for applying deltas only): 480×270 is 0.03 ms/frame with 18,000 damaged pixels, 1920×1080 is 0.17 ms with 230,000 pixels, 3840×2160 is 0.44 ms with 890,000 pixels. All of them can be scaled up to 4K.
- Knobs for lowering the load: `fps`, `scale` / the wallpaper's `size` (internal resolution), `size` (rectangle), `max_steps`, and the expressions in the effect or wallpaper program.
- Raising them too far exceeds the budget and cuts off the frame. If you change the numbers, measure again with `render --time` and `top` and update this section.

## 10. Tests and checks

- `nix develop --command cargo test`: kaze (lexing, parsing, budget, error positions, expected hash values), pack (round trip, invalid packs, limits), fit calculations, comparison of PNGs drawn with `render`.
- On a real machine: `cargo run -- run --pack ...` → `okibi-bg` and `okibi-fx-*` appear in `hyprctl layers`, take a screenshot with `grim` and look at it, watch CPU with `top -p $(pgrep okibi)`.
- Use nix develop for builds.

## 11. Layout (planned)

~~~text
src/main.rs              CLI (run / pack / check / render)
src/config.rs            config.toml
src/pack.rs              reading, writing and validating .okb
src/theme.rs             loading a validated pack and compiling its effects
src/animation.rs         kaze wallpaper frame deltas: preparation, cache, playback
src/wayland/mod.rs       connection, registry, animation playback
src/wayland/layer.rs     layer-shell surfaces
src/wayland/shm.rs       shm buffers (memfd + mmap)
src/wayland/output.rs    output tracking (xdg-output, scale)
src/render/wallpaper.rs  decoding, fit, scaling
src/render/canvas.rs     canvas and compositing
src/kaze/{lexer,parser,compile,vm,builtins}.rs
examples/kumiko/         sample pack assets (still wallpaper + effects)
examples/flow/           sample kaze wallpaper program (lattice and moving lights)
~~~

## 12. Future (v2 and later)

- Triggers: run effects only while music is playing (MPRIS), stop while there is a full-screen window, a different wallpaper when idle.
- Video wallpapers (mp4, etc.).
- Animated WebP/GIF decoder (the policy is to write animations in kaze).
- Fade when switching wallpapers.
- kaze: arrays, strings, multiple entry points (event input).
- Fractional scale (wp_fractional_scale_v1).
- Automatic reload when files change.

## 13. Open questions

- Whether to replace awww or use both.
- Whether to replace tar + zstd with a custom container: no change until it is needed.
- The content and number of the sample effects.
