# AGENTS.md

[日本語](AGENTS_jp.md)

Okibi (熾火, "glowing embers") is a native Wayland app that draws the Hyprland background. A single Rust binary draws still wallpapers (full screen) and effects that move inside small rectangles. The design is in `docs/design.md`; the effect language is in section 5 of that document.

## Current state

The design and the v1 implementation are done. Programmable animated wallpapers written in kaze (internal resolution + wp_viewporter + delta-cache playback) are also implemented. `src/` has the CLI, config, pack, theme, animation, wallpaper, canvas, kaze (lexer, parser, compiler, VM, builtins) and wayland (layer-shell, shm, outputs, viewporter, signals); `examples/kumiko/` and `examples/flow/` have sample packs; `tests/` has tests for kaze, packs, CLI/render and animation.

## Commands

Builds use the Nix development shell, so prefix commands with `nix develop --command`.

~~~bash
nix develop --command cargo build
nix develop --command cargo test
nix develop --command cargo clippy --all-targets     # keep at zero warnings
nix develop --command cargo fmt                      # width 120 (rustfmt.toml)
nix develop --command cargo run -- run --pack x.okb
nix develop --command cargo run -- pack examples/kumiko -o kumiko.okb
nix develop --command cargo run -- render kumiko.okb --effect lantern --size 480x270 --t 0.5 -o f.png
~~~

## Rules

- Commit a still wallpaper (background layer `okibi-bg`) only at startup, when an output changes, or when the theme changes. Never redraw it every frame. For a kaze wallpaper program, delta-cache the frames at the internal resolution and commit each frame with delta updates only (cover is scaled up by wp_viewporter).
- Only the small effect layers (bottom, `okibi-fx-<name>`) move. Do not move or resize a layer (Hyprland damages the layer's whole rectangle on every commit).
- Effects are capped at 15 fps. Do not raise the cap. Lower the internal resolution with `scale`. kaze wallpaper programs are capped at 30 fps.
- A moving surface waits for the `wl_surface.frame` done event before drawing the next frame (nothing is drawn while it is not visible). Hyprland returns done for the layer itself even when it is hidden, so always draw moving content on a desync subsurface.
- Drawing is software rendering into wl_shm. Wallpapers are XRGB8888; effects are ARGB8888 premultiplied. Do not use the GPU (dmabuf, Vulkan, OpenGL).
- Take no input (keyboard_interactivity = None, empty input region). `exclusive_zone` is -1; position with margin.
- Do not apply a blur layerrule to okibi's layers.
- A `.okb` pack is untrusted input. Validate the unpacked size, entry count, paths (relative, no `..`), image dimensions, and the kaze wallpaper program's frame and pixel counts before using it. Never unpack a pack to disk (the playback delta cache for kaze wallpapers goes in `~/.cache/okibi/wall-v1-*.bin`). Do not use the network.
- An effect error must not bring down the process. Stop only that effect; keep the wallpaper and the other effects. Report errors as `file:line:column`.
- kaze is deterministic. It keeps no state between frames. Output depends only on (t, w, h, params, textures, wallpaper). The only randomness is hash1 / hash2.
- If you change the values of kaze builtins (hash, noise, fbm), update the expected values in the tests too (they are part of the specification).
- The English documents are the source of truth. When you change `README.md`, `AGENTS.md` or `docs/*.md`, update the Japanese version (`*_jp.md`) in the same change.
- If you change the visuals or performance, check on a real machine: that the layers appear in `hyprctl layers`, a `grim` screenshot, and CPU with `top -p $(pgrep okibi)`.

## Layout (planned)

~~~text
src/main.rs        CLI (run / pack / check / render)
src/config.rs      ~/.config/okibi/config.toml
src/pack.rs        reading, writing and validating .okb (tar + zstd, read in memory)
src/wayland/       connection, layer-shell, shm buffers, outputs (xdg-output, scale)
src/render/        wallpaper decoding, fit, scaling; canvas
src/kaze/          effect language: lexer, parser, bytecode, VM, builtins
examples/kumiko/   sample pack assets
docs/design.md     design document
docs/kaze-guide.md  user guide (packs, theme.toml, kaze, CLI)
~~~

## Undecided

- How to replace awww (to be decided at adoption time)
