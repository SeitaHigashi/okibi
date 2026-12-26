# okibi（熾火）

[日本語](README.ja.md)

An animated wallpaper app for Hyprland. A single Rust binary that draws still wallpapers, animated wallpapers written in a small language called `kaze`, and small rectangular effects. All drawing is done on the CPU (wl_shm); the GPU is not used.

*Okibi* is Japanese for glowing embers.

**This is a prototype.** It tries putting the animated wallpaper on a separate subsurface and reporting only the changed parts (up to 8 rectangles) to the compositor. The config, the pack format and the CLI may change without notice.

## Build

You need Linux and Nix (with flakes). Running it requires Hyprland (it uses wlr-layer-shell).

```bash
nix develop --command cargo build --release
```

## Usage

A wallpaper is passed as a pack: its assets in a single `.okb` file.

```bash
./target/release/okibi pack examples/flow -o flow.okb
./target/release/okibi check flow.okb
./target/release/okibi run --pack flow.okb
```

Stop other wallpaper daemons such as awww first, so they do not overlap. Quit with Ctrl+C or SIGTERM.

| Command | What it does |
| --- | --- |
| `okibi run [--pack <file.okb>]` | Show the wallpaper |
| `okibi pack <dir> [-o <out.okb>]` | Validate an asset directory and pack it |
| `okibi check <file.okb>` | Validate a pack |
| `okibi render <file.okb> [--effect <name>] --size WxH --t <seconds> -o <out.png>` | Render one frame to a PNG without Wayland |

### Files

| Path | Contents |
| --- | --- |
| `~/.config/okibi/config.toml` | Config (`theme`, `max_fps`, per-output `theme`) |
| `~/.local/share/okibi/themes/<name>.okb` | Packs referred to by name |
| `~/.cache/okibi/` | Frame-delta cache for animations (rebuilt if deleted) |

`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` are used when set.

How to make packs and the `kaze` syntax are in [docs/kaze-guide.md](docs/kaze-guide.md); the design is in [docs/design.md](docs/design.md). Both are in Japanese, and the design document predates the subsurface prototype.

## Power measurements

ThinkPad L13 Gen 4, external 1920×1080 monitor, on AC power. CPU package power with the same 1152×720, 30 fps artwork, averaged over two 60-second runs.

| Power profile | Still image | awww | okibi (prototype) |
| --- | --- | --- | --- |
| power-saver | 1.25 W | 3.48 W | 2.65 W |
| performance | 1.95 W | 4.67 W | 4.09 W |

These results are from one machine and one piece of artwork. The difference may not be the same elsewhere.

## Not yet verified

- Multiple monitors
- Using an animated wallpaper together with effects
- Resuming after a long pause (suspend, screen off, etc.)
- Reloading the config and pack with `SIGUSR1`

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
