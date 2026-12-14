//! CPU rendering presented through GDI for Remote Desktop and machines
//! without a usable GPU. Direct3D on WARP rasterizes the whole swap chain on
//! the CPU and then presents a full window-sized frame, which Remote Desktop
//! must encode and send even when only a button highlight changed. Here egui
//! is rasterized into memory, compared with the previous frame and only the
//! changed tiles are copied to the window with BitBlt. The window redraws
//! only for input, egui repaint requests and terminal output.
//!
//! Separate terminal windows are egui immediate viewports. Each has its own
//! window, input state and software renderer, and is drawn from inside the
//! main window's frame, as eframe does.
use crate::App;
use eframe::UserEvent;
use egui::{
    Context, ImageData, RawInput, TextureId, TexturesDelta, ViewportBuilder, ViewportCommand,
    ViewportId, ViewportIdMap, ViewportInfo, epaint::ImageDelta, viewport::ImmediateViewport,
};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use egui_winit::{
    ActionRequested, accesskit_winit,
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle},
        platform::run_on_demand::EventLoopExtRunOnDemand as _,
        window::{Window, WindowId},
    },
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::Write as _,
    num::NonZeroU32,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Builds the app once the window and surface exist.
pub type Creator<'a> = Box<dyn FnOnce(&Context) -> App + 'a>;

const TILE: usize = 64;
const MAX_TEXTURE: usize = 8192;

/// Rectangles `[x, y, width, height]` covering every pixel that differs
/// between two frames of the same size. Changed tiles in a tile row merge
/// into one span, and identical spans in consecutive rows merge vertically.
pub fn damage(old: &[u32], new: &[u32], width: usize, height: usize) -> Vec<[usize; 4]> {
    debug_assert_eq!(old.len(), width * height);
    debug_assert_eq!(new.len(), width * height);
    let mut out: Vec<[usize; 4]> = Vec::new();
    let mut push = |rect: [usize; 4]| {
        if let Some(last) = out.last_mut()
            && last[0] == rect[0]
            && last[2] == rect[2]
            && last[1] + last[3] == rect[1]
        {
            last[3] += rect[3];
        } else {
            out.push(rect);
        }
    };
    for y0 in (0..height).step_by(TILE) {
        let rows = TILE.min(height - y0);
        let mut span: Option<(usize, usize)> = None;
        for x0 in (0..width).step_by(TILE) {
            let cols = TILE.min(width - x0);
            let changed = (y0..y0 + rows).any(|y| {
                let i = y * width + x0;
                old[i..i + cols] != new[i..i + cols]
            });
            span = match (changed, span) {
                (true, Some((start, _))) => Some((start, x0 + cols)),
                (true, None) => Some((x0, x0 + cols)),
                (false, Some((start, end))) => {
                    push([start, y0, end - start, rows]);
                    None
                }
                (false, None) => None,
            };
        }
        if let Some((start, end)) = span {
            push([start, y0, end - start, rows]);
        }
    }
    out
}

fn clear_pixel(rgba: [f32; 4]) -> u32 {
    let c = |v: f32| (v.clamp(0., 1.) * 255. + 0.5) as u32;
    0xff00_0000 | c(rgba[0]) << 16 | c(rgba[1]) << 8 | c(rgba[2])
}

fn color_image(pixels: &[u32], width: usize, height: usize) -> egui::ColorImage {
    egui::ColorImage::new(
        [width, height],
        pixels
            .iter()
            .map(|p| egui::Color32::from_rgb((p >> 16) as u8, (p >> 8) as u8, *p as u8))
            .collect(),
    )
}

/// Optional per-frame timing, enabled by `HOPTERM_FRAME_LOG=<file>`.
struct FrameLog(std::io::BufWriter<std::fs::File>);

impl FrameLog {
    fn open() -> Option<Self> {
        let path = std::env::var_os("HOPTERM_FRAME_LOG")?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        let mut log = Self(std::io::BufWriter::new(file));
        let _ = writeln!(
            log.0,
            "renderer,ui_ms,raster_ms,present_ms,total_ms,damage_px,window_px"
        );
        Some(log)
    }
}

/// Every texture egui has uploaded, so a window opened later starts with the
/// same font atlas and images. Each window keeps its own software renderer.
#[derive(Default)]
struct Atlas(HashMap<TextureId, ImageDelta>);

impl Atlas {
    fn apply(&mut self, delta: &TexturesDelta) {
        for (id, change) in &delta.set {
            match change.pos {
                None => {
                    self.0.insert(*id, change.clone());
                }
                Some([x, y]) => {
                    let Some(base) = self.0.get_mut(id) else {
                        continue;
                    };
                    let (ImageData::Color(base), ImageData::Color(patch)) =
                        (&mut base.image, &change.image);
                    let base = Arc::make_mut(base);
                    let [bw, bh] = base.size;
                    let [pw, ph] = patch.size;
                    for row in 0..ph.min(bh.saturating_sub(y)) {
                        let cols = pw.min(bw.saturating_sub(x));
                        let to = (y + row) * bw + x;
                        let from = row * pw;
                        base.pixels[to..to + cols]
                            .copy_from_slice(&patch.pixels[from..from + cols]);
                    }
                }
            }
        }
        for id in &delta.free {
            self.0.remove(id);
        }
    }

    fn full(&self) -> TexturesDelta {
        TexturesDelta {
            set: self.0.iter().map(|(id, d)| (*id, d.clone())).collect(),
            free: Vec::new(),
        }
    }
}

/// One native window drawn on the CPU and presented through GDI.
struct Canvas {
    window: Rc<Window>,
    surface: softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>,
    input: egui_winit::State,
    info: ViewportInfo,
    renderer: EguiSoftwareRender,
    frame: Vec<u32>,
    textures: TexturesDelta,
    actions: Vec<ActionRequested>,
    /// The next present must cover the whole window.
    full: bool,
    /// A redraw this runner asked for. Any other redraw is the system
    /// asking for exposed pixels, so it presents the whole window.
    asked: bool,
    shown: bool,
}

impl Canvas {
    fn open(
        ctx: &Context,
        el: &ActiveEventLoop,
        display: &softbuffer::Context<OwnedDisplayHandle>,
        proxy: &EventLoopProxy<UserEvent>,
        id: ViewportId,
        builder: &ViewportBuilder,
    ) -> Result<Self, String> {
        // Keep the window hidden until the first frame is drawn, as eframe does.
        let builder = builder.clone().with_visible(false);
        let window =
            egui_winit::create_window(ctx, el, &builder).map_err(|e| format!("Window: {e}"))?;
        let window = Rc::new(window);
        let mut surface = softbuffer::Surface::new(display, window.clone())
            .map_err(|e| format!("GDI surface: {e}"))?;
        let size = window.inner_size();
        surface
            .resize(
                NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN),
                NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN),
            )
            .map_err(|e| format!("GDI surface size: {e}"))?;
        surface
            .buffer_mut()
            .map_err(|e| format!("GDI buffer: {e}"))?;
        let mut input = egui_winit::State::new(
            ctx.clone(),
            id,
            el,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(MAX_TEXTURE),
        );
        input.init_accesskit(el, &window, proxy.clone());
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, ctx, &window, true);
        Ok(Self {
            window,
            surface,
            input,
            info,
            renderer: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            frame: Vec::new(),
            textures: Default::default(),
            actions: Vec::new(),
            full: true,
            asked: false,
            shown: false,
        })
    }

    fn redraw(&mut self) {
        self.asked = true;
        self.window.request_redraw();
    }

    fn raw_input(&mut self, ctx: &Context) -> RawInput {
        let window = self.window.clone();
        egui_winit::update_viewport_info(&mut self.info, ctx, &window, false);
        self.input.take_egui_input(&window)
    }

    /// Rasterizes `shapes` and presents the changed pixels. Returns the
    /// raster time, present time and pixels sent, or nothing when the window
    /// has no area.
    fn draw(
        &mut self,
        ctx: &Context,
        shapes: Vec<egui::epaint::ClippedShape>,
        pixels_per_point: f32,
        clear: u32,
    ) -> Result<Option<(Duration, Duration, usize)>, String> {
        let size = self.window.inner_size();
        let (width, height) = (size.width as usize, size.height as usize);
        if width == 0 || height == 0 {
            return Ok(None);
        }
        let start = Instant::now();
        let prims = ctx.tessellate(shapes, pixels_per_point);
        self.frame.clear();
        self.frame.resize(width * height, clear);
        let textures = std::mem::take(&mut self.textures);
        self.renderer.render(
            &mut BufferMutRef::new(bytemuck::cast_slice_mut(&mut self.frame), width, height),
            &prims,
            &textures,
            pixels_per_point,
        );
        let raster = start.elapsed();
        let sent = present_frame(self, width, height)?;
        Ok(Some((raster, start.elapsed() - raster, sent)))
    }

    /// Feeds clipboard requests back as input. Screenshots stay queued.
    /// Returns whether another frame is needed.
    fn replay_actions(&mut self) -> bool {
        let mut again = false;
        for action in std::mem::take(&mut self.actions) {
            let event = match action {
                // A minimized window keeps its request until it can draw.
                ActionRequested::Screenshot(data) => {
                    self.actions.push(ActionRequested::Screenshot(data));
                    continue;
                }
                ActionRequested::Cut => egui::Event::Cut,
                ActionRequested::Copy => egui::Event::Copy,
                ActionRequested::Paste => match self.input.clipboard_text() {
                    Some(text) if !text.is_empty() => {
                        egui::Event::Paste(text.replace("\r\n", "\n"))
                    }
                    _ => continue,
                },
            };
            self.input.egui_input_mut().events.push(event);
            again = true;
        }
        again
    }

    fn reveal(&mut self) {
        if !self.shown {
            self.shown = true;
            self.window.set_visible(true);
        }
    }
}

/// Separate terminal windows. egui draws them from inside the main window's
/// frame, so every redraw they need is a redraw of the main window.
#[derive(Default)]
struct Children {
    open: HashMap<ViewportId, Canvas>,
    /// Windows requested during the current frame, opened once it ends.
    create: Vec<(ViewportId, ViewportBuilder)>,
    /// Windows that could not open. Their callers report the failure.
    failed: HashSet<ViewportId>,
    /// Shown during the current frame. Anything else closes.
    used: HashSet<ViewportId>,
    atlas: Atlas,
    /// Texture changes made while drawing a child, for the main window.
    root_textures: TexturesDelta,
    root_redraw: bool,
    repaint: Option<Instant>,
    clear: u32,
    pixels_per_point: f32,
}

impl Children {
    fn share(&mut self, delta: &TexturesDelta) {
        if delta.is_empty() {
            return;
        }
        self.atlas.apply(delta);
        for child in self.open.values_mut() {
            child.textures.append(delta.clone());
        }
        self.root_textures.append(delta.clone());
    }

    fn infos(&self) -> impl Iterator<Item = (ViewportId, ViewportInfo)> + '_ {
        self.open.iter().map(|(id, c)| (*id, c.info.clone()))
    }

    fn find(&mut self, window: WindowId) -> Option<&mut Canvas> {
        self.open.values_mut().find(|c| c.window.id() == window)
    }

    fn schedule(&mut self, delay: Duration) {
        if delay.is_zero() {
            self.root_redraw = true;
        } else if let Some(at) = Instant::now().checked_add(delay) {
            self.repaint = Some(self.repaint.map_or(at, |t| t.min(at)));
        }
    }
}

/// Input for a child whose window opens after this frame. The terminal is
/// laid out at the requested size, so the shell sees no extra resize.
fn unopened(id: ViewportId, builder: &ViewportBuilder, pixels_per_point: f32) -> RawInput {
    let size = builder.inner_size.unwrap_or(egui::vec2(800., 600.));
    let mut raw = RawInput {
        viewport_id: id,
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        max_texture_side: Some(MAX_TEXTURE),
        focused: false,
        ..Default::default()
    };
    raw.viewports.insert(
        id,
        ViewportInfo {
            native_pixels_per_point: Some(pixels_per_point),
            ..Default::default()
        },
    );
    raw
}

/// egui's callback for `show_viewport_immediate`, run inside the main
/// window's frame. A child that failed to open never runs its callback, so
/// the caller can keep the terminal in its tab.
fn draw_child(ctx: &Context, kids: &RefCell<Children>, viewport: ImmediateViewport<'_>) {
    let ImmediateViewport {
        ids,
        builder,
        mut viewport_ui_cb,
    } = viewport;
    let id = ids.this;
    let raw = {
        let mut k = kids.borrow_mut();
        k.used.insert(id);
        if k.failed.contains(&id) {
            return;
        }
        match k.open.get_mut(&id) {
            Some(child) => {
                let mut raw = child.raw_input(ctx);
                raw.viewports = k.infos().collect::<ViewportIdMap<_>>();
                raw
            }
            None => {
                if !k.create.iter().any(|(i, _)| *i == id) {
                    k.create.push((id, builder.clone()));
                }
                k.root_redraw = true;
                unopened(id, &builder, k.pixels_per_point)
            }
        }
    };
    // No borrow may be held here: the callback can open further viewports.
    let mut output = ctx.run(raw, |ctx| viewport_ui_cb(ctx));
    let mut k = kids.borrow_mut();
    k.share(&output.textures_delta);
    let (commands, delay) = output
        .viewport_output
        .remove(&id)
        .map_or((Vec::new(), Duration::MAX), |v| {
            (v.commands, v.repaint_delay)
        });
    let clear = k.clear;
    let Some(child) = k.open.get_mut(&id) else {
        return;
    };
    let window = child.window.clone();
    child.info.events.clear();
    child
        .input
        .handle_platform_output(&window, std::mem::take(&mut output.platform_output));
    egui_winit::process_viewport_commands(
        ctx,
        &mut child.info,
        commands,
        &window,
        &mut child.actions,
    );
    if let Err(reason) = child.draw(ctx, output.shapes, output.pixels_per_point, clear) {
        eprintln!("HopTerm Gdi child window: {reason}");
        k.open.remove(&id);
        k.failed.insert(id);
        k.root_redraw = true;
        return;
    }
    // Screenshots of separate windows are not supported.
    child
        .actions
        .retain(|a| !matches!(a, ActionRequested::Screenshot(_)));
    let again = child.replay_actions() || !child.info.events.is_empty();
    child.reveal();
    if again {
        k.root_redraw = true;
    }
    k.schedule(delay);
}

struct Live {
    canvas: Canvas,
    app: App,
}

struct Runner<'a> {
    viewport: ViewportBuilder,
    create: Option<Creator<'a>>,
    ctx: Context,
    proxy: EventLoopProxy<UserEvent>,
    display: softbuffer::Context<OwnedDisplayHandle>,
    live: Option<Live>,
    kids: Rc<RefCell<Children>>,
    next_repaint: Option<Instant>,
    failure: Option<String>,
    exited: bool,
    log: Option<FrameLog>,
}

impl Runner<'_> {
    fn open(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let mut canvas = Canvas::open(
            &self.ctx,
            el,
            &self.display,
            &self.proxy,
            ViewportId::ROOT,
            &self.viewport,
        )?;
        // Nothing above starts shells or restores sessions, so a failure can
        // still fall back to another renderer.
        let create = self.create.take().ok_or("HopTerm already started")?;
        let app = create(&self.ctx);
        canvas.redraw();
        self.live = Some(Live { canvas, app });
        Ok(())
    }

    fn fail(&mut self, el: &ActiveEventLoop, reason: String) {
        self.failure.get_or_insert(reason);
        self.finish(el);
    }

    fn finish(&mut self, el: &ActiveEventLoop) {
        if let Some(live) = &mut self.live
            && !self.exited
        {
            self.exited = true;
            live.canvas.window.set_visible(false);
            self.kids.borrow_mut().open.clear();
            eframe::App::on_exit(&mut live.app, None);
        }
        el.exit();
    }

    fn redraw_root(&mut self) {
        if let Some(live) = &mut self.live {
            live.canvas.redraw();
        }
    }

    fn paint(&mut self, el: &ActiveEventLoop) {
        let Some(live) = &mut self.live else { return };
        let start = Instant::now();
        let canvas = &mut live.canvas;
        if !std::mem::take(&mut canvas.asked) {
            canvas.full = true;
        }
        let window = canvas.window.clone();
        let mut raw = canvas.raw_input(&self.ctx);
        {
            let mut k = self.kids.borrow_mut();
            k.used.clear();
            k.root_redraw = false;
            k.pixels_per_point = canvas.info.native_pixels_per_point.unwrap_or(1.);
            raw.viewports = k.infos().collect();
        }
        raw.viewports.insert(ViewportId::ROOT, canvas.info.clone());
        let close_requested = raw.viewport().close_requested();
        eframe::App::raw_input_hook(&mut live.app, &self.ctx, &mut raw);
        let app = &mut live.app;
        // Separate windows are drawn by `draw_child` during this call.
        let mut output = self.ctx.run(raw, |ctx| app.draw(ctx, window.as_ref()));
        let canvas = &mut live.canvas;
        canvas.info.events.clear();
        let kids = self.kids.clone();
        let mut guard = kids.borrow_mut();
        let k = &mut *guard;
        k.share(&output.textures_delta);
        canvas.textures.append(std::mem::take(&mut k.root_textures));
        let (commands, repaint_delay) = output
            .viewport_output
            .remove(&ViewportId::ROOT)
            .map_or((Vec::new(), Duration::MAX), |v| {
                (v.commands, v.repaint_delay)
            });
        // Commands the main window sent to a separate window, such as Focus.
        for (id, out) in std::mem::take(&mut output.viewport_output) {
            if let Some(child) = k.open.get_mut(&id) {
                let w = child.window.clone();
                egui_winit::process_viewport_commands(
                    &self.ctx,
                    &mut child.info,
                    out.commands,
                    &w,
                    &mut child.actions,
                );
                if !child.info.events.is_empty() {
                    k.root_redraw = true;
                }
            }
        }
        let close = close_requested && !commands.contains(&ViewportCommand::CancelClose);
        canvas
            .input
            .handle_platform_output(&window, std::mem::take(&mut output.platform_output));
        egui_winit::process_viewport_commands(
            &self.ctx,
            &mut canvas.info,
            commands,
            &window,
            &mut canvas.actions,
        );
        let ui = start.elapsed();
        let clear = clear_pixel(eframe::App::clear_color(
            &live.app,
            &self.ctx.style().visuals,
        ));
        k.clear = clear;
        let mut raster = Duration::ZERO;
        let mut present = Duration::ZERO;
        let mut damaged = 0;
        match canvas.draw(&self.ctx, output.shapes, output.pixels_per_point, clear) {
            Err(reason) => {
                drop(guard);
                return self.fail(el, reason);
            }
            Ok(None) => (),
            Ok(Some((r, p, px))) => {
                (raster, present, damaged) = (r, p, px);
                let screenshots: Vec<_> = canvas
                    .actions
                    .iter()
                    .filter_map(|a| match a {
                        ActionRequested::Screenshot(data) => Some(data.clone()),
                        _ => None,
                    })
                    .collect();
                if !screenshots.is_empty() {
                    let size = window.inner_size();
                    let image = Arc::new(color_image(
                        &canvas.frame,
                        size.width as usize,
                        size.height as usize,
                    ));
                    for user_data in screenshots {
                        canvas
                            .input
                            .egui_input_mut()
                            .events
                            .push(egui::Event::Screenshot {
                                viewport_id: ViewportId::ROOT,
                                user_data,
                                image: image.clone(),
                            });
                    }
                    canvas.redraw();
                }
                canvas
                    .actions
                    .retain(|a| !matches!(a, ActionRequested::Screenshot(_)));
            }
        }
        if canvas.replay_actions() {
            canvas.redraw();
        }
        canvas.reveal();
        if !canvas.info.events.is_empty() {
            canvas.redraw();
        }
        // Close windows the app stopped showing, then open new ones. A new
        // window starts with every texture uploaded so far.
        k.open.retain(|id, _| k.used.contains(id));
        k.failed.retain(|id| k.used.contains(id));
        for (id, builder) in std::mem::take(&mut k.create) {
            if !k.used.contains(&id) {
                continue;
            }
            match Canvas::open(&self.ctx, el, &self.display, &self.proxy, id, &builder) {
                Ok(mut child) => {
                    child.textures = k.atlas.full();
                    k.open.insert(id, child);
                }
                Err(reason) => {
                    eprintln!("HopTerm Gdi child window: {reason}");
                    k.failed.insert(id);
                }
            }
            k.root_redraw = true;
        }
        if std::mem::take(&mut k.root_redraw) {
            canvas.redraw();
        }
        if let Some(at) = k.repaint.take() {
            self.next_repaint = Some(self.next_repaint.map_or(at, |t| t.min(at)));
        }
        if repaint_delay.is_zero() {
            canvas.redraw();
        } else if let Some(at) = Instant::now().checked_add(repaint_delay) {
            self.next_repaint = Some(self.next_repaint.map_or(at, |t| t.min(at)));
        }
        if let Some(log) = &mut self.log {
            let ms = |d: Duration| d.as_secs_f64() * 1000.;
            let size = window.inner_size();
            let _ = writeln!(
                log.0,
                "gdi,{:.2},{:.2},{:.2},{:.2},{damaged},{}",
                ms(ui),
                ms(raster),
                ms(present),
                ms(start.elapsed()),
                size.width as usize * size.height as usize
            );
        }
        drop(guard);
        if close {
            self.finish(el);
        }
    }

    fn child_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let mut paint_now = false;
        {
            let mut k = self.kids.borrow_mut();
            let Some(child) = k.find(id) else { return };
            match event {
                // The child draws during the main window's frame. A system
                // redraw means exposed pixels, so send the whole window.
                WindowEvent::RedrawRequested => child.full = true,
                WindowEvent::CloseRequested => child.info.events.push(egui::ViewportEvent::Close),
                WindowEvent::Destroyed => (),
                event => {
                    let full = matches!(
                        event,
                        WindowEvent::Resized(_)
                            | WindowEvent::ScaleFactorChanged { .. }
                            | WindowEvent::Occluded(false)
                    );
                    let window = child.window.clone();
                    let response = child.input.on_window_event(&window, &event);
                    if full {
                        child.full = true;
                    }
                    paint_now = matches!(event, WindowEvent::Resized(_));
                    if !(response.repaint || full) {
                        return;
                    }
                }
            }
        }
        if paint_now && let Some(live) = &mut self.live {
            // Windows expects a resized window to draw before the event
            // returns, otherwise it shows stale pixels.
            live.canvas.asked = true;
            self.paint(el);
        } else {
            self.redraw_root();
        }
    }
}

/// Copies the changed parts of the rendered frame into the GDI surface and
/// presents only those. Returns how many pixels were sent.
fn present_frame(canvas: &mut Canvas, width: usize, height: usize) -> Result<usize, String> {
    let (w, h) = (
        NonZeroU32::new(width as u32).ok_or("Empty window")?,
        NonZeroU32::new(height as u32).ok_or("Empty window")?,
    );
    canvas
        .surface
        .resize(w, h)
        .map_err(|e| format!("GDI surface size: {e}"))?;
    let mut buffer = canvas
        .surface
        .buffer_mut()
        .map_err(|e| format!("GDI buffer: {e}"))?;
    let rects = if std::mem::take(&mut canvas.full) || buffer.age() == 0 {
        vec![[0, 0, width, height]]
    } else {
        damage(&buffer, &canvas.frame, width, height)
    };
    if rects.is_empty() {
        return Ok(0);
    }
    let mut sent = 0;
    let mut regions = Vec::with_capacity(rects.len());
    for [x, y, rw, rh] in rects {
        for row in y..y + rh {
            let i = row * width + x;
            buffer[i..i + rw].copy_from_slice(&canvas.frame[i..i + rw]);
        }
        sent += rw * rh;
        if let (Some(width), Some(height)) =
            (NonZeroU32::new(rw as u32), NonZeroU32::new(rh as u32))
        {
            regions.push(softbuffer::Rect {
                x: x as u32,
                y: y as u32,
                width,
                height,
            });
        }
    }
    buffer
        .present_with_damage(&regions)
        .map_err(|e| format!("GDI present: {e}"))?;
    Ok(sent)
}

impl ApplicationHandler<UserEvent> for Runner<'_> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.live.is_none()
            && self.create.is_some()
            && let Err(reason) = self.open(el)
        {
            self.fail(el, reason);
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(live) = &mut self.live else { return };
        if live.canvas.window.id() != id {
            return self.child_event(el, id, event);
        }
        let canvas = &mut live.canvas;
        match event {
            WindowEvent::RedrawRequested => self.paint(el),
            WindowEvent::CloseRequested => {
                canvas.info.events.push(egui::ViewportEvent::Close);
                canvas.redraw();
            }
            WindowEvent::Destroyed => self.finish(el),
            event => {
                let full = matches!(
                    event,
                    WindowEvent::Resized(_)
                        | WindowEvent::ScaleFactorChanged { .. }
                        | WindowEvent::Occluded(false)
                );
                let response = canvas.input.on_window_event(&canvas.window, &event);
                if full {
                    canvas.full = true;
                }
                if matches!(event, WindowEvent::Resized(_)) {
                    // Windows expects a resized window to draw before the
                    // event returns, otherwise it shows stale pixels.
                    canvas.asked = true;
                    self.paint(el);
                } else if response.repaint || full {
                    canvas.redraw();
                }
            }
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, event: UserEvent) {
        let Some(live) = &mut self.live else { return };
        match event {
            UserEvent::RequestRepaint {
                viewport_id,
                when,
                cumulative_pass_nr,
            } => {
                let current = self.ctx.cumulative_pass_nr_for(viewport_id);
                if current == cumulative_pass_nr || current == cumulative_pass_nr + 1 {
                    self.next_repaint = Some(self.next_repaint.map_or(when, |t| t.min(when)));
                }
            }
            UserEvent::AccessKitActionRequest(accesskit_winit::Event {
                window_id,
                window_event,
            }) => {
                let mut k = self.kids.borrow_mut();
                let input = if live.canvas.window.id() == window_id {
                    &mut live.canvas.input
                } else if let Some(child) = k.find(window_id) {
                    &mut child.input
                } else {
                    return;
                };
                match window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => {
                        self.ctx.enable_accesskit();
                    }
                    accesskit_winit::WindowEvent::ActionRequested(request) => {
                        input.on_accesskit_action_request(request);
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                        self.ctx.disable_accesskit();
                        return;
                    }
                }
                live.canvas.redraw();
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_repaint {
            Some(at) if at <= Instant::now() => {
                self.next_repaint = None;
                self.redraw_root();
                el.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => el.set_control_flow(ControlFlow::WaitUntil(at)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, el: &ActiveEventLoop) {
        self.finish(el);
        if let Some(log) = &mut self.log {
            let _ = log.0.flush();
        }
    }
}

/// Runs HopTerm in a GDI window on `event_loop`. The caller knows from
/// `create` whether the app started, and so whether to try another renderer.
pub fn run(
    event_loop: &mut EventLoop<UserEvent>,
    viewport: ViewportBuilder,
    create: Creator<'_>,
) -> Result<(), String> {
    let display = softbuffer::Context::new(event_loop.owned_display_handle())
        .map_err(|e| format!("GDI: {e}"))?;
    let ctx = Context::default();
    ctx.set_embed_viewports(false);
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(2).unwrap_or(o.max_passes));
    let kids = Rc::new(RefCell::new(Children::default()));
    {
        let kids = kids.clone();
        Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            draw_child(ctx, &kids, viewport);
        });
    }
    let proxy = event_loop.create_proxy();
    {
        let proxy = proxy.clone();
        ctx.set_request_repaint_callback(move |info| {
            let _ = proxy.send_event(UserEvent::RequestRepaint {
                viewport_id: info.viewport_id,
                when: Instant::now() + info.delay,
                cumulative_pass_nr: info.current_cumulative_pass_nr,
            });
        });
    }
    let mut runner = Runner {
        viewport,
        create: Some(create),
        ctx,
        proxy,
        display,
        live: None,
        kids,
        next_repaint: None,
        failure: None,
        exited: false,
        log: FrameLog::open(),
    };
    let result = event_loop.run_app_on_demand(&mut runner);
    match (result, runner.failure.take()) {
        (_, Some(reason)) => Err(reason),
        (Err(e), None) => Err(e.to_string()),
        (Ok(()), None) if runner.create.is_some() => Err("The GDI window never opened".into()),
        (Ok(()), None) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_frames_send_nothing() {
        let frame = vec![7u32; 200 * 150];
        assert!(damage(&frame, &frame, 200, 150).is_empty());
    }

    #[test]
    fn one_pixel_sends_only_its_tile() {
        let old = vec![0u32; 200 * 150];
        let mut new = old.clone();
        new[70 * 200 + 130] = 1;
        assert_eq!(damage(&old, &new, 200, 150), vec![[128, 64, 64, 64]]);
    }

    #[test]
    fn edge_tiles_are_clipped_to_the_window() {
        let old = vec![0u32; 200 * 150];
        let mut new = old.clone();
        new[149 * 200 + 199] = 1;
        assert_eq!(damage(&old, &new, 200, 150), vec![[192, 128, 8, 22]]);
    }

    #[test]
    fn adjacent_tiles_merge_and_separate_regions_stay_apart() {
        let (w, h) = (320, 192);
        let old = vec![0u32; w * h];
        let mut new = old.clone();
        // A highlight spanning two tiles, and an unrelated cursor far away.
        for x in 60..70 {
            new[10 * w + x] = 1;
        }
        new[150 * w + 300] = 1;
        assert_eq!(
            damage(&old, &new, w, h),
            vec![[0, 0, 128, 64], [256, 128, 64, 64]]
        );
    }

    #[test]
    fn a_tall_change_becomes_one_rectangle() {
        let (w, h) = (256, 256);
        let old = vec![0u32; w * h];
        let mut new = old.clone();
        for y in 0..h {
            new[y * w + 100] = 1;
        }
        assert_eq!(damage(&old, &new, w, h), vec![[64, 0, 64, 256]]);
    }

    #[test]
    fn a_window_opened_later_gets_every_texture_with_patches_applied() {
        use egui::{Color32, ColorImage, TextureOptions};
        let image = |w: usize, h: usize, c: Color32| ColorImage::new([w, h], vec![c; w * h]);
        let font = TextureId::Managed(0);
        let picture = TextureId::Managed(1);
        let mut atlas = Atlas::default();
        atlas.apply(&TexturesDelta {
            set: vec![
                (
                    font,
                    ImageDelta::full(image(4, 3, Color32::BLACK), TextureOptions::LINEAR),
                ),
                (
                    picture,
                    ImageDelta::full(image(1, 1, Color32::RED), TextureOptions::LINEAR),
                ),
            ],
            free: vec![],
        });
        // A glyph added at (2, 1) that would overflow the right edge.
        atlas.apply(&TexturesDelta {
            set: vec![(
                font,
                ImageDelta::partial([2, 1], image(3, 1, Color32::WHITE), TextureOptions::LINEAR),
            )],
            free: vec![picture],
        });
        let full = atlas.full();
        assert_eq!(full.set.len(), 1);
        assert!(full.free.is_empty());
        let (id, delta) = &full.set[0];
        assert_eq!(*id, font);
        assert_eq!(delta.pos, None);
        let ImageData::Color(img) = &delta.image;
        let white: Vec<_> = (0..12)
            .filter(|i| img.pixels[*i] == Color32::WHITE)
            .collect();
        assert_eq!(white, vec![6, 7]);
    }

    #[test]
    fn clear_color_and_screenshot_use_the_same_channel_order() {
        let pixel = clear_pixel([12. / 255., 17. / 255., 26. / 255., 1.]);
        assert_eq!(pixel, 0xff0c111a);
        let image = color_image(&[pixel], 1, 1);
        assert_eq!(image.pixels[0], egui::Color32::from_rgb(12, 17, 26));
    }
}
