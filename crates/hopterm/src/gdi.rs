//! CPU rendering presented through GDI for Remote Desktop and machines
//! without a usable GPU. Direct3D on WARP rasterizes the whole swap chain on
//! the CPU and then presents a full window-sized frame, which Remote Desktop
//! must encode and send even when only a button highlight changed. Here egui
//! is rasterized into memory, compared with the previous frame and only the
//! changed tiles are copied to the window with BitBlt. The window redraws
//! only for input, egui repaint requests and terminal output.
use crate::App;
use eframe::UserEvent;
use egui::{Context, ViewportBuilder, ViewportCommand, ViewportId, ViewportInfo};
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
    io::Write as _,
    num::NonZeroU32,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Builds the app once the window and surface exist.
pub type Creator<'a> = Box<dyn FnOnce(&Context) -> App + 'a>;

const TILE: usize = 64;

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

struct Live {
    window: Rc<Window>,
    surface: softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>,
    input: egui_winit::State,
    info: ViewportInfo,
    app: App,
    renderer: EguiSoftwareRender,
    frame: Vec<u32>,
    textures: egui::TexturesDelta,
    actions: Vec<ActionRequested>,
    /// The next present must cover the whole window.
    full: bool,
    /// A redraw this runner asked for. Any other redraw is the system
    /// asking for exposed pixels, so it presents the whole window.
    asked: bool,
    shown: bool,
}

impl Live {
    fn redraw(&mut self) {
        self.asked = true;
        self.window.request_redraw();
    }
}

struct Runner<'a> {
    viewport: ViewportBuilder,
    create: Option<Creator<'a>>,
    ctx: Context,
    proxy: EventLoopProxy<UserEvent>,
    display: softbuffer::Context<OwnedDisplayHandle>,
    live: Option<Live>,
    next_repaint: Option<Instant>,
    failure: Option<String>,
    exited: bool,
    log: Option<FrameLog>,
}

impl Runner<'_> {
    fn open(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        // Keep the window hidden until the first frame is drawn, as eframe does.
        let builder = self.viewport.clone().with_visible(false);
        let window = egui_winit::create_window(&self.ctx, el, &builder)
            .map_err(|e| format!("Window: {e}"))?;
        let window = Rc::new(window);
        let mut surface = softbuffer::Surface::new(&self.display, window.clone())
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
            self.ctx.clone(),
            ViewportId::ROOT,
            el,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(8192),
        );
        input.init_accesskit(el, &window, self.proxy.clone());
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        // Nothing above starts shells or restores sessions, so a failure can
        // still fall back to another renderer.
        let create = self.create.take().ok_or("HopTerm already started")?;
        let app = create(&self.ctx);
        let mut live = Live {
            window,
            surface,
            input,
            info,
            app,
            renderer: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            frame: Vec::new(),
            textures: Default::default(),
            actions: Vec::new(),
            full: true,
            asked: false,
            shown: false,
        };
        live.redraw();
        self.live = Some(live);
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
            live.window.set_visible(false);
            eframe::App::on_exit(&mut live.app, None);
        }
        el.exit();
    }

    fn paint(&mut self, el: &ActiveEventLoop) {
        let Some(live) = &mut self.live else { return };
        let start = Instant::now();
        if !std::mem::take(&mut live.asked) {
            live.full = true;
        }
        let window = live.window.clone();
        egui_winit::update_viewport_info(&mut live.info, &self.ctx, &window, false);
        let mut raw = live.input.take_egui_input(&window);
        raw.viewports = std::iter::once((ViewportId::ROOT, live.info.clone())).collect();
        let close_requested = raw.viewport().close_requested();
        eframe::App::raw_input_hook(&mut live.app, &self.ctx, &mut raw);
        let app = &mut live.app;
        let mut output = self.ctx.run(raw, |ctx| app.draw(ctx, window.as_ref()));
        live.info.events.clear();
        let (commands, repaint_delay) = output
            .viewport_output
            .remove(&ViewportId::ROOT)
            .map_or((Vec::new(), Duration::MAX), |v| {
                (v.commands, v.repaint_delay)
            });
        let close = close_requested && !commands.contains(&ViewportCommand::CancelClose);
        live.input
            .handle_platform_output(&window, std::mem::take(&mut output.platform_output));
        egui_winit::process_viewport_commands(
            &self.ctx,
            &mut live.info,
            commands,
            &window,
            &mut live.actions,
        );
        let ui = start.elapsed();
        live.textures.append(output.textures_delta);
        let size = window.inner_size();
        let (width, height) = (size.width as usize, size.height as usize);
        let mut raster = Duration::ZERO;
        let mut present = Duration::ZERO;
        let mut damaged = 0;
        if width > 0 && height > 0 {
            let prims = self.ctx.tessellate(output.shapes, output.pixels_per_point);
            let clear = clear_pixel(eframe::App::clear_color(
                &live.app,
                &self.ctx.style().visuals,
            ));
            live.frame.clear();
            live.frame.resize(width * height, clear);
            let textures = std::mem::take(&mut live.textures);
            live.renderer.render(
                &mut BufferMutRef::new(bytemuck::cast_slice_mut(&mut live.frame), width, height),
                &prims,
                &textures,
                output.pixels_per_point,
            );
            raster = start.elapsed() - ui;
            match present_frame(live, width, height) {
                Ok(px) => damaged = px,
                Err(reason) => return self.fail(el, reason),
            }
            present = start.elapsed() - ui - raster;
            let screenshots: Vec<_> = live
                .actions
                .iter()
                .filter_map(|a| match a {
                    ActionRequested::Screenshot(data) => Some(data.clone()),
                    _ => None,
                })
                .collect();
            if !screenshots.is_empty() {
                let image = Arc::new(color_image(&live.frame, width, height));
                for user_data in screenshots {
                    live.input
                        .egui_input_mut()
                        .events
                        .push(egui::Event::Screenshot {
                            viewport_id: ViewportId::ROOT,
                            user_data,
                            image: image.clone(),
                        });
                }
                live.redraw();
            }
            live.actions
                .retain(|a| !matches!(a, ActionRequested::Screenshot(_)));
        }
        for action in std::mem::take(&mut live.actions) {
            let event = match action {
                // A minimized window keeps its request until it can draw.
                ActionRequested::Screenshot(data) => {
                    live.actions.push(ActionRequested::Screenshot(data));
                    continue;
                }
                ActionRequested::Cut => egui::Event::Cut,
                ActionRequested::Copy => egui::Event::Copy,
                ActionRequested::Paste => match live.input.clipboard_text() {
                    Some(text) if !text.is_empty() => {
                        egui::Event::Paste(text.replace("\r\n", "\n"))
                    }
                    _ => continue,
                },
            };
            live.input.egui_input_mut().events.push(event);
            live.redraw();
        }
        if !live.shown {
            live.shown = true;
            window.set_visible(true);
        }
        if !live.info.events.is_empty() {
            live.redraw();
        }
        if repaint_delay.is_zero() {
            live.redraw();
        } else if let Some(at) = Instant::now().checked_add(repaint_delay) {
            self.next_repaint = Some(self.next_repaint.map_or(at, |t| t.min(at)));
        }
        if let Some(log) = &mut self.log {
            let ms = |d: Duration| d.as_secs_f64() * 1000.;
            let _ = writeln!(
                log.0,
                "gdi,{:.2},{:.2},{:.2},{:.2},{damaged},{}",
                ms(ui),
                ms(raster),
                ms(present),
                ms(start.elapsed()),
                width * height
            );
        }
        if close {
            self.finish(el);
        }
    }
}

/// Copies the changed parts of the rendered frame into the GDI surface and
/// presents only those. Returns how many pixels were sent.
fn present_frame(live: &mut Live, width: usize, height: usize) -> Result<usize, String> {
    let (w, h) = (
        NonZeroU32::new(width as u32).ok_or("Empty window")?,
        NonZeroU32::new(height as u32).ok_or("Empty window")?,
    );
    live.surface
        .resize(w, h)
        .map_err(|e| format!("GDI surface size: {e}"))?;
    let mut buffer = live
        .surface
        .buffer_mut()
        .map_err(|e| format!("GDI buffer: {e}"))?;
    let rects = if std::mem::take(&mut live.full) || buffer.age() == 0 {
        vec![[0, 0, width, height]]
    } else {
        damage(&buffer, &live.frame, width, height)
    };
    if rects.is_empty() {
        return Ok(0);
    }
    let mut sent = 0;
    let mut regions = Vec::with_capacity(rects.len());
    for [x, y, rw, rh] in rects {
        for row in y..y + rh {
            let i = row * width + x;
            buffer[i..i + rw].copy_from_slice(&live.frame[i..i + rw]);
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
        if live.window.id() != id {
            return;
        }
        match event {
            WindowEvent::RedrawRequested => self.paint(el),
            WindowEvent::CloseRequested => {
                live.info.events.push(egui::ViewportEvent::Close);
                live.redraw();
            }
            WindowEvent::Destroyed => self.finish(el),
            event => {
                let full = matches!(
                    event,
                    WindowEvent::Resized(_)
                        | WindowEvent::ScaleFactorChanged { .. }
                        | WindowEvent::Occluded(false)
                );
                let response = live.input.on_window_event(&live.window, &event);
                if full {
                    live.full = true;
                }
                if matches!(event, WindowEvent::Resized(_)) {
                    // Windows expects a resized window to draw before the
                    // event returns, otherwise it shows stale pixels.
                    live.asked = true;
                    self.paint(el);
                } else if response.repaint || full {
                    live.redraw();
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
            UserEvent::AccessKitActionRequest(accesskit_winit::Event { window_event, .. }) => {
                match window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => {
                        self.ctx.enable_accesskit();
                        live.redraw();
                    }
                    accesskit_winit::WindowEvent::ActionRequested(request) => {
                        live.input.on_accesskit_action_request(request);
                        live.redraw();
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                        self.ctx.disable_accesskit();
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_repaint {
            Some(at) if at <= Instant::now() => {
                self.next_repaint = None;
                if let Some(live) = &mut self.live {
                    live.redraw();
                }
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
    // Separate native windows are unavailable here. Detached terminals stay
    // in their tab and say so.
    ctx.set_embed_viewports(true);
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(2).unwrap_or(o.max_passes));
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
    fn clear_color_and_screenshot_use_the_same_channel_order() {
        let pixel = clear_pixel([12. / 255., 17. / 255., 26. / 255., 1.]);
        assert_eq!(pixel, 0xff0c111a);
        let image = color_image(&[pixel], 1, 1);
        assert_eq!(image.pixels[0], egui::Color32::from_rgb(12, 17, 26));
    }
}
