pub mod shm;

use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use calloop_wayland_source::WaylandSource;
use wayland_client::protocol::wl_buffer;
use wayland_client::protocol::wl_callback;
use wayland_client::protocol::wl_compositor;
use wayland_client::protocol::wl_output;
use wayland_client::protocol::wl_region;
use wayland_client::protocol::wl_registry;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_shm_pool;
use wayland_client::protocol::wl_subcompositor;
use wayland_client::protocol::wl_subsurface;
use wayland_client::protocol::wl_surface;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1;

use crate::animation::Animation;
use crate::canvas::Canvas;
use crate::config::{self, Config};
use crate::damage::{self, Rect};
use crate::theme::LoadedTheme;
use crate::wallpaper::Background;

use zwlr_layer_shell_v1::Layer as WlrLayer;
use zwlr_layer_surface_v1::{Anchor as LsAnchor, KeyboardInteractivity};

const EFFECT_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 15);

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn signal_handler(sig: libc::c_int) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = sig as u8;
        unsafe {
            libc::write(fd, &b as *const u8 as *const libc::c_void, 1);
        }
    }
}

fn install_signal_pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe2: {}", std::io::Error::last_os_error()));
    }
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    SIGNAL_WRITE_FD.store(write_fd.as_raw_fd(), Ordering::SeqCst);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = signal_handler as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART;
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGUSR1] {
            if libc::sigaction(sig, &sa, ptr::null_mut()) != 0 {
                return Err(format!("sigaction: {}", std::io::Error::last_os_error()));
            }
        }
    }
    Ok((read_fd, write_fd))
}

pub struct BufferUData {
    free: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
struct OutputUData {
    id: u32,
}

#[derive(Clone, Copy)]
struct LayerUData {
    key: u64,
}

struct OutputState {
    registry_name: u32,
    wl_output: wl_output::WlOutput,
    xdg_output: Option<zxdg_output_v1::ZxdgOutputV1>,
    name: Option<String>,
    scale: i32,
    loaded: Option<Arc<LoadedTheme>>,
    theme_spec_loaded: Option<String>,
    theme_failed: bool,
    built: bool,
    bg_key: Option<u64>,
    fx_keys: Vec<u64>,
    background: Option<Arc<Background>>,
    animation: Option<AnimPlayback>,
    needs_rebuild: bool,
}

struct AnimPlayback {
    anim: Arc<Animation>,
    start: Instant,
    shown: usize,
    done: bool,
    commits: u64,
    skips: u64,
    damaged_px: u64,
    damage_rects: u64,
}

/// Desynchronised subsurface that shows everything that moves. The layer surface is committed once with `still`, so
/// Hyprland repaints only the rectangles damaged on the child instead of the whole layer. Hyprland also holds back
/// frame callbacks of a hidden subsurface, which it does not do for the layer surface itself.
struct AnimChild {
    surface: wl_surface::WlSurface,
    subsurface: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
    still: shm::ShmBuffer,
    /// Damage per frame step, see `damage::step_rects`. Empty for effects.
    steps: Vec<Vec<Rect>>,
    frame_index: usize,
}

impl AnimChild {
    fn new(
        qh: &QueueHandle<State>,
        compositor: &wl_compositor::WlCompositor,
        subcompositor: &wl_subcompositor::WlSubcompositor,
        viewporter: &wp_viewporter::WpViewporter,
        parent: &wl_surface::WlSurface,
        still: shm::ShmBuffer,
    ) -> AnimChild {
        let surface = compositor.create_surface(qh, ());
        let region = compositor.create_region(qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let subsurface = subcompositor.get_subsurface(&surface, parent, qh, ());
        subsurface.set_desync();
        let viewport = viewporter.get_viewport(&surface, qh, ());
        AnimChild { surface, subsurface, viewport, still, steps: Vec::new(), frame_index: 0 }
    }

    /// Shows `still` on the layer surface, which also makes the child appear.
    fn commit_parent(&self, parent: &wl_surface::WlSurface, viewport: &wp_viewport::WpViewport, lw: u32, lh: u32) {
        viewport.set_destination(lw as i32, lh as i32);
        self.still.mark_busy();
        parent.attach(Some(&self.still.buffer), 0, 0);
        parent.damage_buffer(0, 0, self.still.width, self.still.height);
        parent.commit();
    }
}

enum LayerKind {
    Background,
    Effect { effect_index: usize, theme: Arc<LoadedTheme> },
}

impl LayerKind {
    fn is_effect(&self) -> bool {
        matches!(self, LayerKind::Effect { .. })
    }
}

struct FrameState {
    n: u64,
    start: Instant,
    last_frame: Option<Vec<u8>>,
    stopped: bool,
}

struct Layer {
    output_id: u32,
    surface: wl_surface::WlSurface,
    layer_surface: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: wp_viewport::WpViewport,
    kind: LayerKind,
    configured: Option<(u32, u32)>,
    needs_attach: bool,
    buffers: Vec<shm::ShmBuffer>,
    buffer_frames: Vec<i64>,
    buf_size: (i32, i32),
    frame: Option<FrameState>,
    child: Option<AnimChild>,
    /// A committed frame has not been shown yet. Compositors hold this back while the surface is not visible, so
    /// nothing is drawn behind fullscreen windows or on a sleeping output.
    awaiting_frame: bool,
    /// An animation frame came due while `awaiting_frame` was set.
    frame_due: bool,
}

impl Layer {
    fn can_draw_effect(&self) -> bool {
        self.kind.is_effect()
            && self.configured.is_some()
            && !self.needs_attach
            && !self.awaiting_frame
            && self.frame.as_ref().is_some_and(|f| !f.stopped)
    }
}

pub struct State {
    qh: QueueHandle<State>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    xdg_output_mgr: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    outputs: HashMap<u32, OutputState>,
    next_output_id: u32,
    layers: HashMap<u64, Layer>,
    next_layer_id: u64,
    retired_buffers: Vec<shm::ShmBuffer>,
    pack_override: Option<String>,
    config: Config,
    running: bool,
    reload_requested: bool,
    anim_timer_active: bool,
    effect_timer_active: bool,
    anim_scratch: Vec<u8>,
    anim_decomp: Option<zstd::bulk::Decompressor<'static>>,
}

impl State {
    fn new(qh: QueueHandle<State>, pack_override: Option<String>, config: Config) -> State {
        State {
            qh,
            compositor: None,
            shm: None,
            layer_shell: None,
            viewporter: None,
            subcompositor: None,
            xdg_output_mgr: None,
            outputs: HashMap::new(),
            next_output_id: 1,
            layers: HashMap::new(),
            next_layer_id: 1,
            retired_buffers: Vec::new(),
            pack_override,
            config,
            running: true,
            reload_requested: false,
            anim_timer_active: false,
            effect_timer_active: false,
            anim_scratch: Vec::new(),
            anim_decomp: zstd::bulk::Decompressor::new().ok(),
        }
    }

    fn attach_xdg_output(&mut self, qh: &QueueHandle<State>) {
        let Some(mgr) = self.xdg_output_mgr.clone() else { return };
        for (id, out) in self.outputs.iter_mut() {
            if out.xdg_output.is_none() {
                let xdg = mgr.get_xdg_output(&out.wl_output, qh, OutputUData { id: *id });
                out.xdg_output = Some(xdg);
            }
        }
    }

    fn destroy_layer(&mut self, key: u64) {
        if let Some(mut layer) = self.layers.remove(&key) {
            if let Some(child) = layer.child.take() {
                self.destroy_child(child);
            }
            layer.layer_surface.destroy();
            layer.viewport.destroy();
            layer.surface.destroy();
            self.retired_buffers.extend(layer.buffers);
        }
    }

    fn destroy_child(&mut self, child: AnimChild) {
        child.subsurface.destroy();
        child.viewport.destroy();
        child.surface.destroy();
        self.retired_buffers.push(child.still);
    }

    fn teardown_output_layers(&mut self, output_id: u32) {
        let (bg, fx) = match self.outputs.get(&output_id) {
            Some(o) => (o.bg_key, o.fx_keys.clone()),
            None => (None, Vec::new()),
        };
        if let Some(k) = bg {
            self.destroy_layer(k);
        }
        for k in fx {
            self.destroy_layer(k);
        }
        if let Some(o) = self.outputs.get_mut(&output_id) {
            o.bg_key = None;
            o.fx_keys.clear();
            o.built = false;
            o.background = None;
            o.animation = None;
        }
    }

    fn do_reload(&mut self) {
        match Config::load_default() {
            Ok(c) => self.config = c,
            Err(e) => eprintln!("okibi: {e}"),
        }
        let ids: Vec<u32> = self.outputs.keys().copied().collect();
        for id in ids {
            self.teardown_output_layers(id);
            if let Some(o) = self.outputs.get_mut(&id) {
                o.loaded = None;
                o.theme_spec_loaded = None;
                o.theme_failed = false;
            }
        }
    }

    fn sync(&mut self) {
        if self.reload_requested {
            self.reload_requested = false;
            self.do_reload();
        }
        // If there is no xdg-output manager, fall back to synthetic output names.
        if self.xdg_output_mgr.is_none() {
            for (id, o) in self.outputs.iter_mut() {
                if o.name.is_none() {
                    o.name = Some(format!("output-{id}"));
                }
            }
        }
        let ids: Vec<u32> = self.outputs.keys().copied().collect();
        for id in ids {
            if !self.outputs.contains_key(&id) {
                continue;
            }
            self.sync_output_theme(id);
            if self.outputs.get(&id).is_some_and(|o| o.needs_rebuild) {
                if let Some(o) = self.outputs.get_mut(&id) {
                    o.needs_rebuild = false;
                }
                self.teardown_output_layers(id);
            }
            self.ensure_output_layers(id);
            self.process_output_layers(id);
        }
    }

    fn sync_output_theme(&mut self, id: u32) {
        let Some(out) = self.outputs.get(&id) else { return };
        if out.loaded.is_some() || out.theme_failed {
            return;
        }
        let name = out.name.clone();
        if name.is_none() {
            // Wait for the output name before resolving per-output overrides.
            return;
        }
        let spec = self.config.theme_for_output(name.as_deref(), self.pack_override.as_deref());
        let Some(spec) = spec else { return };
        if self.outputs.get(&id).and_then(|o| o.theme_spec_loaded.as_deref()) == Some(spec.as_str()) {
            return;
        }
        if let Some(o) = self.outputs.get_mut(&id) {
            o.theme_spec_loaded = Some(spec.clone());
        }
        let path = config::resolve_theme(&spec);
        match LoadedTheme::load(&path, true) {
            Ok(theme) => {
                if let Some(o) = self.outputs.get_mut(&id) {
                    o.loaded = Some(Arc::new(theme));
                }
            }
            Err(e) => {
                eprintln!("okibi: {}", e);
                if let Some(o) = self.outputs.get_mut(&id) {
                    o.theme_failed = true;
                }
            }
        }
    }

    fn ensure_output_layers(&mut self, id: u32) {
        let (built, loaded) = match self.outputs.get(&id) {
            Some(o) => (o.built, o.loaded.clone()),
            None => return,
        };
        if built {
            return;
        }
        let Some(theme) = loaded else { return };
        if let Some(o) = self.outputs.get_mut(&id) {
            o.built = true;
        }
        match self.create_layer(id, LayerKind::Background) {
            Ok(key) => {
                if let Some(o) = self.outputs.get_mut(&id) {
                    o.bg_key = Some(key);
                }
            }
            Err(e) => eprintln!("okibi: background layer: {e}"),
        }
        for (i, eff) in theme.effects.iter().enumerate() {
            if eff.program.is_none() {
                continue;
            }
            let kind = LayerKind::Effect { effect_index: i, theme: theme.clone() };
            match self.create_layer(id, kind) {
                Ok(key) => {
                    if let Some(o) = self.outputs.get_mut(&id) {
                        o.fx_keys.push(key);
                    }
                }
                Err(e) => eprintln!("okibi: effect '{}' layer: {e}", eff.cfg.name),
            }
        }
    }

    fn create_layer(&mut self, output_id: u32, kind: LayerKind) -> Result<u64, String> {
        let compositor = self.compositor.clone().ok_or("missing wl_compositor")?;
        let layer_shell = self.layer_shell.clone().ok_or("missing zwlr_layer_shell_v1")?;
        let viewporter = self.viewporter.clone().ok_or("missing wp_viewporter")?;
        let wl_output = self.outputs.get(&output_id).map(|o| o.wl_output.clone()).ok_or("missing output")?;
        let key = self.next_layer_id;
        self.next_layer_id += 1;
        let qh = self.qh.clone();
        let surface = compositor.create_surface(&qh, ());
        let region = compositor.create_region(&qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let viewport = viewporter.get_viewport(&surface, &qh, ());
        let layer_surface = match &kind {
            LayerKind::Background => {
                let ls = layer_shell.get_layer_surface(
                    &surface,
                    Some(&wl_output),
                    WlrLayer::Background,
                    "okibi-bg".to_string(),
                    &qh,
                    LayerUData { key },
                );
                ls.set_anchor(LsAnchor::Top | LsAnchor::Bottom | LsAnchor::Left | LsAnchor::Right);
                ls.set_size(0, 0);
                ls.set_exclusive_zone(-1);
                ls.set_margin(0, 0, 0, 0);
                ls.set_keyboard_interactivity(KeyboardInteractivity::None);
                ls
            }
            LayerKind::Effect { effect_index, theme } => {
                let eff = &theme.effects[*effect_index];
                let mut anchor = LsAnchor::empty();
                let a = eff.anchor;
                if a.top {
                    anchor |= LsAnchor::Top;
                }
                if a.bottom {
                    anchor |= LsAnchor::Bottom;
                }
                if a.left {
                    anchor |= LsAnchor::Left;
                }
                if a.right {
                    anchor |= LsAnchor::Right;
                }
                let mx = eff.cfg.margin[0].round() as i32;
                let my = eff.cfg.margin[1].round() as i32;
                let top = if a.top { my } else { 0 };
                let bottom = if a.bottom { my } else { 0 };
                let left = if a.left { mx } else { 0 };
                let right = if a.right { mx } else { 0 };
                let namespace = format!("okibi-fx-{}", eff.cfg.name);
                let ls = layer_shell.get_layer_surface(
                    &surface,
                    Some(&wl_output),
                    WlrLayer::Bottom,
                    namespace,
                    &qh,
                    LayerUData { key },
                );
                ls.set_anchor(anchor);
                ls.set_size(eff.cfg.size[0], eff.cfg.size[1]);
                ls.set_margin(top, right, bottom, left);
                ls.set_exclusive_zone(-1);
                ls.set_keyboard_interactivity(KeyboardInteractivity::None);
                ls
            }
        };
        let layer = Layer {
            output_id,
            surface: surface.clone(),
            layer_surface,
            viewport,
            kind,
            configured: None,
            needs_attach: false,
            buffers: Vec::new(),
            buffer_frames: Vec::new(),
            buf_size: (0, 0),
            frame: None,
            child: None,
            awaiting_frame: false,
            frame_due: false,
        };
        self.layers.insert(key, layer);
        surface.commit();
        Ok(key)
    }

    fn process_output_layers(&mut self, output_id: u32) {
        let (bg, fx, has_bg) = match self.outputs.get(&output_id) {
            Some(o) => (o.bg_key, o.fx_keys.clone(), o.background.is_some()),
            None => return,
        };
        if let Some(key) = bg {
            let needs = self.layers.get(&key).is_some_and(|l| l.configured.is_some() && l.needs_attach);
            if needs {
                if let Err(e) = self.attach_background(key) {
                    eprintln!("okibi: background: {e}");
                    if let Some(l) = self.layers.get_mut(&key) {
                        l.needs_attach = false;
                    }
                }
            }
        }
        let has_bg = has_bg || self.outputs.get(&output_id).is_some_and(|o| o.background.is_some());
        if !has_bg {
            return;
        }
        for key in fx {
            let needs =
                self.layers.get(&key).is_some_and(|l| l.configured.is_some() && l.needs_attach && l.frame.is_none());
            if needs {
                if let Err(e) = self.attach_effect_initial(key) {
                    eprintln!("okibi: effect: {e}");
                    if let Some(l) = self.layers.get_mut(&key) {
                        l.needs_attach = false;
                    }
                }
            }
        }
    }

    fn ensure_layer_buffers(&mut self, key: u64, w: i32, h: i32, format: wl_shm::Format) -> Result<(), String> {
        self.ensure_layer_buffers_n(key, w, h, format, 2)
    }

    fn ensure_layer_buffers_n(
        &mut self,
        key: u64,
        w: i32,
        h: i32,
        format: wl_shm::Format,
        count: usize,
    ) -> Result<(), String> {
        let need = match self.layers.get(&key) {
            Some(l) => l.buffers.is_empty() || l.buffers.len() != count || l.buf_size != (w, h),
            None => return Ok(()),
        };
        if !need {
            return Ok(());
        }
        let shm = self.shm.clone().ok_or("missing wl_shm")?;
        let mut new_bufs = Vec::with_capacity(count);
        for _ in 0..count {
            new_bufs.push(shm::create_buffer(&shm, &self.qh, w, h, format)?);
        }
        let old = {
            let Some(layer) = self.layers.get_mut(&key) else {
                return Ok(());
            };
            let old = std::mem::replace(&mut layer.buffers, new_bufs);
            layer.buffer_frames = vec![-1; count];
            layer.buf_size = (w, h);
            old
        };
        self.retired_buffers.extend(old);
        Ok(())
    }

    fn attach_background(&mut self, key: u64) -> Result<(), String> {
        let (output_id, logical) = match self.layers.get(&key) {
            Some(l) => (l.output_id, l.configured.ok_or("not configured")?),
            None => return Ok(()),
        };
        let (theme, scale) = match self.outputs.get(&output_id) {
            Some(o) => (o.loaded.clone().ok_or("missing theme")?, o.scale),
            None => return Ok(()),
        };
        let lw = logical.0.max(1);
        let lh = logical.1.max(1);
        let px_w = ((lw as f64 * scale as f64).round() as i32).max(1);
        let px_h = ((lh as f64 * scale as f64).round() as i32).max(1);
        if theme.is_program_wallpaper() {
            return self.attach_background_animation(key, output_id, lw, lh, px_w, px_h, &theme);
        }
        let bg = Arc::new(theme.render_background(px_w as u32, px_h as u32)?);
        self.ensure_layer_buffers(key, px_w, px_h, wl_shm::Format::Xrgb8888)?;
        let (surface, buffer, idx) = {
            let layer = self.layers.get_mut(&key).ok_or("missing layer")?;
            let Some(idx) = layer.buffers.iter().position(|b| b.is_free()) else {
                return Ok(());
            };
            {
                let b = &mut layer.buffers[idx];
                b.write_pixels(&bg.pixels);
                b.mark_busy();
            }
            (layer.surface.clone(), layer.buffers[idx].buffer.clone(), idx)
        };
        let _ = idx;
        let (viewport, lw, lh) = {
            let layer = self.layers.get(&key).ok_or("missing layer")?;
            let (lw, lh) = layer.configured.unwrap_or(logical);
            (layer.viewport.clone(), lw, lh)
        };
        viewport.set_destination(lw as i32, lh as i32);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, px_w, px_h);
        surface.commit();
        if let Some(l) = self.layers.get_mut(&key) {
            l.needs_attach = false;
        }
        if let Some(o) = self.outputs.get_mut(&output_id) {
            o.background = Some(bg);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn attach_background_animation(
        &mut self,
        key: u64,
        output_id: u32,
        lw: u32,
        lh: u32,
        px_w: i32,
        px_h: i32,
        theme: &LoadedTheme,
    ) -> Result<(), String> {
        // For cover with an explicit internal canvas size, keep the wallpaper
        // buffer at the program's internal resolution and let wp_viewporter
        // scale it on the compositor. This makes deltas and commits much smaller.
        let fast_size = if theme.fit == crate::pack::Fit::Cover {
            theme.wallpaper_program.as_ref().and_then(|p| p.size)
        } else {
            None
        };
        let (anim_w, anim_h) = match fast_size {
            Some([w, h]) => (w as i32, h as i32),
            None => (px_w, px_h),
        };
        let existing = self.outputs.get(&output_id).and_then(|o| o.animation.as_ref()).map(|p| p.anim.clone());
        let anim = match existing {
            Some(a) if a.width == anim_w as u32 && a.height == anim_h as u32 => a,
            _ => Arc::new(theme.prepare_wallpaper_program(anim_w as u32, anim_h as u32)?),
        };
        // Animated wallpapers use a single buffer: the compositor releases it
        // long before the next frame, and this avoids applying deltas twice.
        self.ensure_layer_buffers_n(key, anim_w, anim_h, wl_shm::Format::Xrgb8888, 1)?;
        let background = if fast_size.is_some() && !theme.effects.is_empty() {
            Arc::new(theme.render_background_at(px_w as u32, px_h as u32, 0.0)?)
        } else {
            anim.first.clone()
        };
        self.outputs.get_mut(&output_id).ok_or("missing output")?.background = Some(background);
        let crop =
            fast_size.and_then(|_| damage::cover_crop(anim_w as usize, anim_h as usize, lw as usize, lh as usize));
        if let (Some(crop), true) = (crop, self.subcompositor.is_some()) {
            self.attach_animation_child(key, output_id, lw, lh, crop, anim)?;
            return Ok(());
        }
        let (surface, buffer, viewport) = {
            let layer = self.layers.get_mut(&key).ok_or("missing layer")?;
            let Some(idx) = layer.buffers.iter().position(|b| b.is_free()) else {
                return Ok(());
            };
            let b = &mut layer.buffers[idx];
            b.write_pixels(&anim.first.pixels);
            b.mark_busy();
            if idx >= layer.buffer_frames.len() {
                layer.buffer_frames.resize(idx + 1, -1);
            }
            layer.buffer_frames[idx] = 0;
            (layer.surface.clone(), layer.buffers[idx].buffer.clone(), layer.viewport.clone())
        };
        if fast_size.is_some() {
            let bw = anim_w as f64;
            let bh = anim_h as f64;
            let targ_w = lw as f64;
            let targ_h = lh as f64;
            let (sw, sh) =
                if bw / bh > targ_w / targ_h { (bh * targ_w / targ_h, bh) } else { (bw, bw * targ_h / targ_w) };
            let sx = (bw - sw) / 2.0;
            let sy = (bh - sh) / 2.0;
            viewport.set_source(sx, sy, sw, sh);
            viewport.set_destination(lw as i32, lh as i32);
        } else {
            viewport.set_destination(lw as i32, lh as i32);
        }
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, anim_w, anim_h);
        surface.commit();
        self.start_playback(key, output_id, anim);
        Ok(())
    }

    fn start_playback(&mut self, key: u64, output_id: u32, anim: Arc<Animation>) {
        if let Some(l) = self.layers.get_mut(&key) {
            l.needs_attach = false;
            // A callback of a replaced child surface never arrives.
            l.awaiting_frame = false;
            l.frame_due = false;
        }
        if let Some(o) = self.outputs.get_mut(&output_id) {
            o.animation = Some(AnimPlayback {
                anim,
                start: Instant::now(),
                shown: 0,
                done: false,
                commits: 0,
                skips: 0,
                damaged_px: 0,
                damage_rects: 0,
            });
        }
        unsafe {
            libc::malloc_trim(0);
        }
    }

    fn attach_animation_child(
        &mut self,
        key: u64,
        output_id: u32,
        lw: u32,
        lh: u32,
        crop: Rect,
        anim: Arc<Animation>,
    ) -> Result<(), String> {
        let compositor = self.compositor.as_ref().ok_or("missing wl_compositor")?;
        let subcompositor = self.subcompositor.as_ref().ok_or("missing wl_subcompositor")?;
        let viewporter = self.viewporter.as_ref().ok_or("missing wp_viewporter")?;
        let shm = self.shm.as_ref().ok_or("missing wl_shm")?;
        let (w, h) = (crop.w as i32, crop.h as i32);
        // Both buffers hold the full frame and show only the crop, so deltas apply straight into them.
        let (fw, fh) = (anim.width as i32, anim.height as i32);
        let mut still = shm::create_view_buffer(shm, &self.qh, fw, fh, crop, wl_shm::Format::Xrgb8888)?;
        let mut moving = shm::create_view_buffer(shm, &self.qh, fw, fh, crop, wl_shm::Format::Xrgb8888)?;
        still.write_pixels(&anim.first.pixels);
        moving.write_pixels(&anim.first.pixels);
        // Prototype knob to compare rectangle limits; 8 kept compositor CPU at the full-damage level.
        let max = std::env::var("OKIBI_MAX_RECTS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let steps = damage::step_rects(&anim, crop, max)?;

        let layer = self.layers.get_mut(&key).ok_or("missing layer")?;
        let old = layer.child.take();
        let mut child = AnimChild::new(&self.qh, compositor, subcompositor, viewporter, &layer.surface, still);
        child.steps = steps;
        child.viewport.set_destination(lw as i32, lh as i32);
        moving.mark_busy();
        child.surface.attach(Some(&moving.buffer), 0, 0);
        child.surface.damage_buffer(0, 0, w, h);
        child.surface.commit();

        // Committing the parent adds the child and is the only time the layer itself changes.
        child.commit_parent(&layer.surface, &layer.viewport, lw, lh);

        self.retired_buffers.extend(std::mem::replace(&mut layer.buffers, vec![moving]));
        layer.buf_size = (w, h);
        layer.child = Some(child);
        if let Some(old) = old {
            self.destroy_child(old);
        }
        self.start_playback(key, output_id, anim);
        Ok(())
    }

    /// Returns the damaged pixel and rectangle counts, or None if the buffer is still held by the compositor.
    fn render_child_frame(&mut self, key: u64, anim: &Animation, target: usize) -> Result<Option<(u64, u64)>, String> {
        let decomp = self.anim_decomp.as_mut().ok_or("missing zstd decompressor")?;
        let qh = &self.qh;
        let Some(layer) = self.layers.get_mut(&key) else { return Ok(None) };
        let (Some(child), Some(buffer)) = (layer.child.as_mut(), layer.buffers.first_mut()) else {
            return Ok(None);
        };
        if !buffer.is_free() {
            return Ok(None);
        }
        let mut step = child.frame_index;
        child.frame_index =
            anim.bring_to_reuse(buffer.pixels_mut(), Some(step), target, &mut self.anim_scratch, decomp)?;
        // Every step passed, including the wrap back to frame 0, so skipped frames are covered.
        let mut rects: Vec<Rect> = Vec::new();
        while step != child.frame_index {
            step = (step + 1) % child.steps.len();
            rects.extend_from_slice(&child.steps[step]);
        }
        // After a long stall the steps add up to thousands of rectangles; one full damage is cheaper.
        if rects.len() > 256 {
            rects = vec![Rect { x: 0, y: 0, w: buffer.width as usize, h: buffer.height as usize }];
        }
        if rects.is_empty() {
            return Ok(Some((0, 0)));
        }
        buffer.mark_busy();
        child.surface.attach(Some(&buffer.buffer), 0, 0);
        for r in &rects {
            child.surface.damage_buffer(r.x as i32, r.y as i32, r.w as i32, r.h as i32);
        }
        child.surface.frame(qh, LayerUData { key });
        child.surface.commit();
        layer.awaiting_frame = true;
        Ok(Some((rects.iter().map(|r| (r.w * r.h) as u64).sum(), rects.len() as u64)))
    }

    fn has_active_animation(&self) -> bool {
        // `frame_due`: hidden, so there is nothing to wake up for until the compositor asks for the next frame.
        self.outputs.values().any(|o| {
            o.bg_key.and_then(|k| self.layers.get(&k)).is_some_and(|l| !l.frame_due)
                && o.animation.as_ref().is_some_and(|p| !p.done)
        })
    }

    fn ensure_anim_timer(&mut self, loop_handle: &LoopHandle<State>) {
        if self.anim_timer_active || !self.has_active_animation() {
            return;
        }
        let timer = Timer::from_deadline(Instant::now());
        match loop_handle.insert_source(timer, |_deadline, _, state: &mut State| {
            match state.tick_animation(Instant::now()) {
                Some(deadline) => TimeoutAction::ToInstant(deadline),
                None => {
                    state.anim_timer_active = false;
                    TimeoutAction::Drop
                }
            }
        }) {
            Ok(_) => self.anim_timer_active = true,
            Err(e) => eprintln!("okibi: animation timer: {e}"),
        }
    }

    /// Runs the effect clock only while an effect can draw. One clock serves all effects, so the compositor repaints
    /// once per tick.
    fn ensure_effect_timer(&mut self, loop_handle: &LoopHandle<State>) {
        if self.effect_timer_active || !self.layers.values().any(Layer::can_draw_effect) {
            return;
        }
        match loop_handle.insert_source(Timer::immediate(), |_, _, state: &mut State| {
            state.effect_timer_active = state.layers.values().any(Layer::can_draw_effect);
            if !state.effect_timer_active {
                return TimeoutAction::Drop;
            }
            state.tick();
            TimeoutAction::ToDuration(EFFECT_INTERVAL)
        }) {
            Ok(_) => self.effect_timer_active = true,
            Err(e) => eprintln!("okibi: effect timer: {e}"),
        }
    }

    fn tick_animation(&mut self, now: Instant) -> Option<Instant> {
        let ids: Vec<u32> = self.outputs.keys().copied().collect();
        let mut next_deadline: Option<Instant> = None;
        for oid in ids {
            let Some((anim, start, shown, bg_key, done)) = self.outputs.get(&oid).and_then(|o| {
                let p = o.animation.as_ref()?;
                let bg_key = o.bg_key?;
                Some((p.anim.clone(), p.start, p.shown, bg_key, p.done))
            }) else {
                continue;
            };
            if done {
                continue;
            }
            let elapsed = now.saturating_duration_since(start).as_millis() as u64;
            let target = anim.frame_at(elapsed);
            let finished = anim.is_finished(elapsed);
            if finished {
                if target == shown {
                    if let Some(o) = self.outputs.get_mut(&oid) {
                        if let Some(p) = &mut o.animation {
                            p.done = true;
                        }
                    }
                } else {
                    match self.render_animation_frame(bg_key, &anim, target) {
                        Ok(true) => {
                            if let Some(o) = self.outputs.get_mut(&oid) {
                                if let Some(p) = &mut o.animation {
                                    p.shown = target;
                                    p.done = true;
                                    p.commits += 1;
                                }
                            }
                        }
                        Ok(false) => {
                            if let Some(o) = self.outputs.get_mut(&oid) {
                                if let Some(p) = &mut o.animation {
                                    p.skips += 1;
                                }
                            }
                            let retry = now + Duration::from_millis(1);
                            next_deadline = Some(next_deadline.map_or(retry, |d| d.min(retry)));
                        }
                        Err(e) => {
                            eprintln!("okibi: animation: {e}");
                            if let Some(o) = self.outputs.get_mut(&oid) {
                                if let Some(p) = &mut o.animation {
                                    p.done = true;
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(boundary) = anim.next_boundary_ms(elapsed) {
                let deadline = start + Duration::from_millis(boundary);
                let deadline = if deadline <= now { now + Duration::from_millis(1) } else { deadline };
                next_deadline = Some(next_deadline.map_or(deadline, |d| d.min(deadline)));
            }
            if target != shown {
                match self.render_animation_frame(bg_key, &anim, target) {
                    Ok(true) => {
                        if let Some(o) = self.outputs.get_mut(&oid) {
                            if let Some(p) = &mut o.animation {
                                p.shown = target;
                                p.commits += 1;
                            }
                        }
                    }
                    Ok(false) => {
                        if let Some(o) = self.outputs.get_mut(&oid) {
                            if let Some(p) = &mut o.animation {
                                p.skips += 1;
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("okibi: animation: {e}");
                        if let Some(o) = self.outputs.get_mut(&oid) {
                            if let Some(p) = &mut o.animation {
                                p.done = true;
                            }
                        }
                    }
                }
            }
        }
        next_deadline.filter(|_| self.has_active_animation())
    }

    fn render_animation_frame(&mut self, key: u64, anim: &Animation, target: usize) -> Result<bool, String> {
        if let Some(layer) = self.layers.get_mut(&key).filter(|l| l.awaiting_frame) {
            layer.frame_due = true;
            return Ok(false);
        }
        if self.layers.get(&key).is_some_and(|l| l.child.is_some()) {
            let Some((px, rects)) = self.render_child_frame(key, anim, target)? else { return Ok(false) };
            if let Some(o) = self.outputs.values_mut().find(|o| o.bg_key == Some(key)) {
                if let Some(p) = &mut o.animation {
                    p.damaged_px += px;
                    p.damage_rects += rects;
                }
            }
            return Ok(true);
        }
        let (surface, buffer, px_w, px_h) = {
            let Some(layer) = self.layers.get_mut(&key) else {
                return Ok(false);
            };
            if layer.configured.is_none() {
                return Ok(false);
            }
            let Some(idx) = layer.buffers.iter().position(|b| b.is_free()) else {
                return Ok(false);
            };
            let old = layer.buffer_frames.get(idx).copied().unwrap_or(-1);
            let current = if old >= 0 { Some(old as usize) } else { None };
            let state = {
                let dst = layer.buffers[idx].pixels_mut();
                match self.anim_decomp.as_mut() {
                    Some(decomp) => anim.bring_to_reuse(dst, current, target, &mut self.anim_scratch, decomp)?,
                    None => {
                        let mut scratch = Vec::new();
                        let mut decomp = zstd::bulk::Decompressor::new().map_err(|e| e.to_string())?;
                        anim.bring_to_reuse(dst, current, target, &mut scratch, &mut decomp)?
                    }
                }
            };
            if idx >= layer.buffer_frames.len() {
                layer.buffer_frames.resize(idx + 1, -1);
            }
            layer.buffer_frames[idx] = state as i64;
            layer.buffers[idx].mark_busy();
            layer.awaiting_frame = true;
            let px_w = anim.width as i32;
            let px_h = anim.height as i32;
            (layer.surface.clone(), layer.buffers[idx].buffer.clone(), px_w, px_h)
        };
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, px_w, px_h);
        surface.frame(&self.qh, LayerUData { key });
        surface.commit();
        Ok(true)
    }

    fn attach_effect_initial(&mut self, key: u64) -> Result<(), String> {
        let (output_id, logical, effect_index, theme) = match self.layers.get(&key) {
            Some(l) => {
                let (ei, th) = match &l.kind {
                    LayerKind::Effect { effect_index, theme } => (*effect_index, theme.clone()),
                    LayerKind::Background => return Ok(()),
                };
                (l.output_id, l.configured.ok_or("not configured")?, ei, th)
            }
            None => return Ok(()),
        };
        let (scale, bg) = match self.outputs.get(&output_id) {
            Some(o) => (o.scale, o.background.clone()),
            None => return Ok(()),
        };
        let eff = &theme.effects[effect_index];
        let lw = logical.0.max(1);
        let lh = logical.1.max(1);
        let px_w = ((lw as f64 * scale as f64 * eff.cfg.scale as f64).round() as i32).max(1);
        let px_h = ((lh as f64 * scale as f64 * eff.cfg.scale as f64).round() as i32).max(1);
        let canvas = match theme.render_effect(effect_index, px_w as u32, px_h as u32, 0.0, bg.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{e}");
                if let Some(l) = self.layers.get_mut(&key) {
                    l.needs_attach = false;
                    l.frame = Some(FrameState { n: 0, start: Instant::now(), last_frame: None, stopped: true });
                }
                return Ok(());
            }
        };
        self.ensure_layer_buffers(key, px_w, px_h, wl_shm::Format::Argb8888)?;
        // Without wl_subcompositor the effect is drawn on the layer surface itself.
        if let (Some(compositor), Some(subcompositor), Some(viewporter), Some(shm), Some(layer)) =
            (&self.compositor, &self.subcompositor, &self.viewporter, &self.shm, self.layers.get_mut(&key))
        {
            // A new memfd is zeroed, so this single pixel is transparent.
            let clear = shm::create_buffer(shm, &self.qh, 1, 1, wl_shm::Format::Argb8888)?;
            layer.child = Some(AnimChild::new(&self.qh, compositor, subcompositor, viewporter, &layer.surface, clear));
        }
        let committed = self.commit_effect_canvas(key, lw, lh, px_w, px_h, &canvas)?;
        if let Some(l) = self.layers.get_mut(&key) {
            if let Some(child) = &l.child {
                child.commit_parent(&l.surface, &l.viewport, lw, lh);
            }
            l.needs_attach = false;
            l.frame = Some(FrameState {
                n: 0,
                start: Instant::now(),
                last_frame: if committed { Some(canvas.data) } else { None },
                stopped: false,
            });
        }
        Ok(())
    }

    /// Copies the canvas into a free buffer and commits it. Returns false if no buffer was free.
    fn commit_effect_canvas(
        &mut self,
        key: u64,
        lw: u32,
        lh: u32,
        px_w: i32,
        px_h: i32,
        canvas: &Canvas,
    ) -> Result<bool, String> {
        let (surface, buffer, viewport) = {
            let layer = self.layers.get_mut(&key).ok_or("missing layer")?;
            let Some(idx) = layer.buffers.iter().position(|b| b.is_free()) else {
                return Ok(false);
            };
            {
                let b = &mut layer.buffers[idx];
                b.write_bytes(&canvas.data);
                b.mark_busy();
            }
            layer.awaiting_frame = true;
            let (surface, viewport) = match &layer.child {
                Some(child) => (&child.surface, &child.viewport),
                None => (&layer.surface, &layer.viewport),
            };
            (surface.clone(), layer.buffers[idx].buffer.clone(), viewport.clone())
        };
        viewport.set_destination(lw as i32, lh as i32);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, px_w, px_h);
        surface.frame(&self.qh, LayerUData { key });
        surface.commit();
        Ok(true)
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let keys: Vec<u64> = self.layers.iter().filter_map(|(k, l)| l.can_draw_effect().then_some(*k)).collect();
        let max_fps = self.config.max_fps.clamp(1, 15);
        for key in keys {
            let (output_id, logical, effect_index, theme, n, start, buf_size) = {
                let Some(l) = self.layers.get(&key) else { continue };
                let (ei, th) = match &l.kind {
                    LayerKind::Effect { effect_index, theme } => (*effect_index, theme.clone()),
                    LayerKind::Background => continue,
                };
                let Some(f) = &l.frame else { continue };
                if f.stopped {
                    continue;
                }
                let Some(conf) = l.configured else { continue };
                (l.output_id, conf, ei, th, f.n, f.start, l.buf_size)
            };
            let eff = &theme.effects[effect_index];
            let fps = eff.cfg.fps.min(max_fps).max(1);
            let elapsed = now.saturating_duration_since(start).as_secs_f64();
            let target = (elapsed * fps as f64).floor() as u64;
            if target <= n {
                continue;
            }
            if let Some(l) = self.layers.get_mut(&key) {
                if let Some(f) = &mut l.frame {
                    f.n = target;
                }
            }
            let t = target as f32 / fps as f32;
            let bg = self.outputs.get(&output_id).and_then(|o| o.background.clone());
            let (px_w, px_h) = buf_size;
            if px_w <= 0 || px_h <= 0 {
                continue;
            }
            let canvas = match theme.render_effect(effect_index, px_w as u32, px_h as u32, t, bg.as_deref()) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{e}");
                    if let Some(l) = self.layers.get_mut(&key) {
                        if let Some(f) = &mut l.frame {
                            f.stopped = true;
                        }
                    }
                    continue;
                }
            };
            let last_frame = self.layers.get(&key).and_then(|l| l.frame.as_ref()?.last_frame.as_ref());
            if last_frame == Some(&canvas.data) {
                continue;
            }
            match self.commit_effect_canvas(key, logical.0.max(1), logical.1.max(1), px_w, px_h, &canvas) {
                Ok(true) => {
                    if let Some(l) = self.layers.get_mut(&key) {
                        if let Some(f) = &mut l.frame {
                            f.last_frame = Some(canvas.data);
                        }
                    }
                }
                Ok(false) => {}
                Err(e) => eprintln!("okibi: effect: {e}"),
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_compositor" => {
                    let v = version.min(4);
                    state.compositor = Some(registry.bind::<wl_compositor::WlCompositor, _, _>(name, v, qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    let v = version.min(4);
                    state.layer_shell =
                        Some(registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(name, v, qh, ()));
                }
                "wl_subcompositor" => {
                    state.subcompositor =
                        Some(registry.bind::<wl_subcompositor::WlSubcompositor, _, _>(name, 1, qh, ()));
                }
                "wp_viewporter" => {
                    state.viewporter = Some(registry.bind::<wp_viewporter::WpViewporter, _, _>(name, 1, qh, ()));
                }
                "zxdg_output_manager_v1" => {
                    let v = version.min(3);
                    state.xdg_output_mgr =
                        Some(registry.bind::<zxdg_output_manager_v1::ZxdgOutputManagerV1, _, _>(name, v, qh, ()));
                    state.attach_xdg_output(qh);
                }
                "wl_output" => {
                    let id = state.next_output_id;
                    state.next_output_id += 1;
                    let v = version.min(4);
                    let output = registry.bind::<wl_output::WlOutput, _, _>(name, v, qh, OutputUData { id });
                    let xdg = state.xdg_output_mgr.clone().map(|m| m.get_xdg_output(&output, qh, OutputUData { id }));
                    state.outputs.insert(
                        id,
                        OutputState {
                            registry_name: name,
                            wl_output: output,
                            xdg_output: xdg,
                            name: None,
                            scale: 1,
                            loaded: None,
                            theme_spec_loaded: None,
                            theme_failed: false,
                            built: false,
                            bg_key: None,
                            fx_keys: Vec::new(),
                            background: None,
                            animation: None,
                            needs_rebuild: false,
                        },
                    );
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                let id = state.outputs.iter().find(|(_, o)| o.registry_name == name).map(|(id, _)| *id);
                if let Some(id) = id {
                    state.teardown_output_layers(id);
                    if let Some(o) = state.outputs.remove(&id) {
                        if let Some(xdg) = o.xdg_output {
                            xdg.destroy();
                        }
                        o.wl_output.release();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, OutputUData> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        data: &OutputUData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Scale { factor } => {
                if factor > 0 {
                    if let Some(o) = state.outputs.get_mut(&data.id) {
                        if o.scale != factor {
                            o.scale = factor;
                            o.needs_rebuild = true;
                        }
                    }
                }
            }
            wl_output::Event::Name { name } => {
                if let Some(o) = state.outputs.get_mut(&data.id) {
                    if o.name.is_none() {
                        o.name = Some(name);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, OutputUData> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        data: &OutputUData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_output_v1::Event::Name { name } = event {
            if let Some(o) = state.outputs.get_mut(&data.id) {
                o.name = Some(name);
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, LayerUData> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        data: &LayerUData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                if let Some(layer) = state.layers.get(&data.key) {
                    layer.layer_surface.ack_configure(serial);
                    let lw = width.max(1);
                    let lh = height.max(1);
                    if let Some(layer) = state.layers.get_mut(&data.key) {
                        // Compositors repeat the configure whenever they arrange layers; redraw only for a new size.
                        layer.needs_attach |= layer.configured != Some((lw, lh));
                        layer.configured = Some((lw, lh));
                    }
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                // The compositor closed the surface (e.g. output removed); drop it.
                state.destroy_layer(data.key);
                let oid = state
                    .outputs
                    .iter()
                    .find(|(_, o)| o.bg_key == Some(data.key) || o.fx_keys.contains(&data.key))
                    .map(|(id, _)| *id);
                if let Some(oid) = oid {
                    if let Some(o) = state.outputs.get_mut(&oid) {
                        if o.bg_key == Some(data.key) {
                            o.bg_key = None;
                        }
                        o.fx_keys.retain(|k| *k != data.key);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, LayerUData> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        data: &LayerUData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            let Some(layer) = state.layers.get_mut(&data.key) else { return };
            layer.awaiting_frame = false;
            // Catch up now instead of at the next frame boundary, or a 30 Hz output would play at half speed.
            if std::mem::take(&mut layer.frame_due) {
                state.tick_animation(Instant::now());
            }
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferUData> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        data: &BufferUData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            data.free.store(true, Ordering::Release);
        }
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);

pub fn run_app(pack_override: Option<String>) -> Result<(), String> {
    let config = Config::load_default()?;
    let conn = Connection::connect_to_env().map_err(|e| format!("failed to connect to Wayland: {e}"))?;
    let mut event_queue = conn.new_event_queue::<State>();
    let qh = event_queue.handle();
    let mut state = State::new(qh.clone(), pack_override, config);
    conn.display().get_registry(&qh, ());
    event_queue.roundtrip(&mut state).map_err(|e| format!("Wayland roundtrip: {e}"))?;
    // Receive output names/scales from xdg-output / wl_output.
    event_queue.roundtrip(&mut state).map_err(|e| format!("Wayland roundtrip: {e}"))?;
    if state.compositor.is_none() || state.shm.is_none() {
        return Err("compositor lacks required wl_compositor/wl_shm globals".into());
    }
    if state.layer_shell.is_none() {
        return Err("compositor lacks zwlr_layer_shell_v1".into());
    }
    if state.viewporter.is_none() {
        return Err("compositor lacks wp_viewporter".into());
    }

    let mut event_loop: EventLoop<State> = EventLoop::try_new().map_err(|e| format!("event loop: {e}"))?;
    let loop_handle = event_loop.handle();

    let (read_fd, write_fd) = install_signal_pipe()?;
    loop_handle
        .insert_source(Generic::new(read_fd, Interest::READ, Mode::Level), move |_, fd, state: &mut State| {
            let mut buf = [0u8; 32];
            loop {
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if n <= 0 {
                    break;
                }
                for &sig in &buf[..n as usize] {
                    match sig as i32 {
                        libc::SIGUSR1 => state.reload_requested = true,
                        libc::SIGINT | libc::SIGTERM => state.running = false,
                        _ => {}
                    }
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| format!("signal source: {e}"))?;

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|e| format!("Wayland source: {e}"))?;

    state.sync();
    state.ensure_anim_timer(&loop_handle);
    state.ensure_effect_timer(&loop_handle);
    while state.running {
        event_loop.dispatch(None, &mut state).map_err(|e| format!("event loop: {e}"))?;
        state.sync();
        state.ensure_anim_timer(&loop_handle);
        state.ensure_effect_timer(&loop_handle);
    }
    if std::env::var_os("OKIBI_ANIM_STATS").is_some() {
        for o in state.outputs.values() {
            if let Some(p) = &o.animation {
                eprintln!("animation: committed {} frames, skipped {}", p.commits, p.skips);
                let n = p.commits.max(1);
                eprintln!(
                    "animation: subsurface damage per frame: {} px in {} rects",
                    p.damaged_px / n,
                    p.damage_rects / n
                );
            }
        }
    }
    // Keep the signal pipe write end alive until exit.
    drop(write_fd);
    let _ = loop_handle;
    Ok(())
}
