//! Zero-spin native OpenGL + winit runner replacing `eframe`.
//!
//! Guarantees:
//! 1. `ControlFlow::Poll` is never used (`Wait` or `WaitUntil` only).
//! 2. While `window_hidden == true`, all UI repaints are suppressed, GPU caches/textures are
//!    freed on transition to tray, the Win32 working set is trimmed once while parked, and
//!    the UI thread sleeps in kernel `WaitMessage()` at 0.0% CPU.

use std::ffi::CString;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{ViewportCommand, ViewportId, ViewportInfo, ViewportOutput};
use egui_winit::ActionRequested;
use glow::HasContext as _;
use glutin::config::{ConfigTemplateBuilder, GlConfig as _};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext as _, PossiblyCurrentContext,
    PossiblyCurrentGlContext as _,
};
use glutin::display::{GetGlDisplay as _, GlDisplay as _};
use glutin::surface::{
    GlSurface as _, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface,
};
use glutin_winit::{ApiPreference, DisplayBuilder};
use raw_window_handle::HasWindowHandle as _;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Icon, Window, WindowAttributes, WindowId};

#[derive(Debug, Clone)]
pub enum RunnerEvent {
    RequestRepaint(Instant),
    WakeFromTray,
}

pub struct NativeWindowConfig {
    pub title: String,
    pub inner_size: [f32; 2],
    pub min_inner_size: [f32; 2],
    pub decorations: bool,
    pub icon_rgba: Option<(Vec<u8>, u32, u32)>,
}

pub trait NativeApp {
    fn update(&mut self, ctx: &egui::Context, window: &Window);
    fn take_hide_request(&mut self) -> bool;
    fn should_close_to_tray(&self) -> bool;
    fn explicit_quit_requested(&self) -> bool;
    fn on_hide_to_tray(&mut self, ctx: &egui::Context, window: &Window);
    fn on_restore_from_tray(&mut self);
    fn on_focus_gained(&mut self) {}
    fn on_exit(&mut self);
}

pub type AppFactory = Box<
    dyn FnOnce(
        &egui::Context,
        &Window,
        Arc<dyn Fn() + Send + Sync>,
    ) -> Box<dyn NativeApp>,
>;

// Drop order matters: GL context & surface MUST be destroyed BEFORE the native Window.
struct GlState {
    gl_context: Option<PossiblyCurrentContext>,
    gl_surface: Surface<WindowSurface>,
    gl: Arc<glow::Context>,
    window: Window,
}

impl GlState {
    fn create(event_loop: &ActiveEventLoop, cfg: &NativeWindowConfig) -> Result<Self, String> {
        let mut attrs = WindowAttributes::default()
            .with_title(cfg.title.clone())
            .with_decorations(cfg.decorations)
            .with_transparent(true)
            .with_resizable(true)
            .with_inner_size(LogicalSize::new(
                f64::from(cfg.inner_size[0]),
                f64::from(cfg.inner_size[1]),
            ))
            .with_min_inner_size(LogicalSize::new(
                f64::from(cfg.min_inner_size[0]),
                f64::from(cfg.min_inner_size[1]),
            ))
            .with_visible(false);

        if let Some((rgba, w, h)) = &cfg.icon_rgba {
            if let Ok(icon) = Icon::from_rgba(rgba.clone(), *w, *h) {
                attrs = attrs.with_window_icon(Some(icon));
            }
        }

        // Request a hardware-accelerated, non-MSAA 8-bit alpha framebuffer for true per-pixel
        // background translucency at minimal CPU/GPU cost (DWM on Windows composites framebuffer
        // alpha directly via `with_transparent(true)` without requiring legacy `WGL_TRANSPARENT_ARB`).
        let mut hw_alpha_template = ConfigTemplateBuilder::new()
            .prefer_hardware_accelerated(Some(true))
            .with_alpha_size(8)
            .with_depth_size(0)
            .with_stencil_size(0);
        if !cfg!(target_os = "windows") {
            hw_alpha_template = hw_alpha_template.with_transparency(true);
        }

        let pick_config = |configs: Box<dyn Iterator<Item = glutin::config::Config> + '_>| {
            configs
                .reduce(|best, cfg| {
                    // Strongly prioritize GPU hardware acceleration over software GDI/Mesa,
                    // then 8-bit alpha for translucency, then 0x MSAA (egui uses own AA).
                    let score = |c: &glutin::config::Config| {
                        (
                            c.hardware_accelerated(),
                            c.alpha_size() >= 8,
                            c.num_samples() == 0,
                            c.alpha_size(),
                        )
                    };
                    if score(&cfg) > score(&best) {
                        cfg
                    } else {
                        best
                    }
                })
                .expect("No compatible OpenGL configuration available")
        };

        let (window, gl_config) = match DisplayBuilder::new()
            .with_preference(ApiPreference::FallbackEgl)
            .with_window_attributes(Some(attrs.clone()))
            .build(event_loop, hw_alpha_template, pick_config)
        {
            Ok(pair) => pair,
            Err(_) => {
                // Fallback 1: hardware-accelerated without explicit alpha/transparency filter.
                let hw_fallback = ConfigTemplateBuilder::new()
                    .prefer_hardware_accelerated(Some(true))
                    .with_depth_size(0)
                    .with_stencil_size(0)
                    .with_transparency(false);
                match DisplayBuilder::new()
                    .with_preference(ApiPreference::FallbackEgl)
                    .with_window_attributes(Some(attrs.clone()))
                    .build(event_loop, hw_fallback, pick_config)
                {
                    Ok(pair) => pair,
                    Err(_) => {
                        // Fallback 2: any available GL configuration.
                        let any_fallback = ConfigTemplateBuilder::new()
                            .prefer_hardware_accelerated(None)
                            .with_depth_size(0)
                            .with_stencil_size(0)
                            .with_transparency(false);
                        DisplayBuilder::new()
                            .with_preference(ApiPreference::FallbackEgl)
                            .with_window_attributes(Some(attrs.clone()))
                            .build(event_loop, any_fallback, pick_config)
                            .map_err(|e| format!("DisplayBuilder failed: {e}"))?
                    }
                }
            }
        };

        let window = match window {
            Some(w) => w,
            None => glutin_winit::finalize_window(event_loop, attrs, &gl_config)
                .map_err(|e| format!("finalize_window failed: {e}"))?,
        };

        let raw_wh = window
            .window_handle()
            .map_err(|e| format!("window_handle failed: {e}"))?
            .as_raw();

        let primary_ctx = ContextAttributesBuilder::new().build(Some(raw_wh));
        let fallback_ctx = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(Some(raw_wh));

        let gl_display = gl_config.display();
        let not_current = unsafe {
            gl_display
                .create_context(&gl_config, &primary_ctx)
                .or_else(|_| gl_display.create_context(&gl_config, &fallback_ctx))
                .map_err(|e| format!("GL create_context failed: {e}"))?
        };

        let (w_px, h_px): (u32, u32) = window.inner_size().into();
        let surf_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw_wh,
            NonZeroU32::new(w_px.max(1)).unwrap(),
            NonZeroU32::new(h_px.max(1)).unwrap(),
        );
        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &surf_attrs)
                .map_err(|e| format!("create_window_surface failed: {e}"))?
        };
        let gl_context = not_current
            .make_current(&gl_surface)
            .map_err(|e| format!("make_current failed: {e}"))?;

        let _ = gl_surface.set_swap_interval(&gl_context, SwapInterval::Wait(NonZeroU32::MIN));

        let gl = unsafe {
            Arc::new(glow::Context::from_loader_function(|s| {
                let cstr = CString::new(s).expect("valid C proc name");
                gl_display.get_proc_address(&cstr)
            }))
        };

        Ok(Self {
            gl_context: Some(gl_context),
            gl_surface,
            gl,
            window,
        })
    }

    fn resize(&self, physical_size: winit::dpi::PhysicalSize<u32>) {
        if physical_size.width == 0 || physical_size.height == 0 {
            return;
        }
        if let Some(ref ctx) = self.gl_context {
            let w = NonZeroU32::new(physical_size.width).unwrap();
            let h = NonZeroU32::new(physical_size.height).unwrap();
            self.gl_surface.resize(ctx, w, h);
        }
    }

    fn swap_buffers(&self) {
        if let Some(ref ctx) = self.gl_context {
            let _ = self.gl_surface.swap_buffers(ctx);
        }
    }

    fn release_context(&mut self) {
        if let Some(ctx) = self.gl_context.take() {
            let _ = ctx.make_not_current();
        }
    }
}

struct ActiveRunner {
    gl_state: GlState,
    egui_ctx: egui::Context,
    egui_winit: egui_winit::State,
    painter: egui_glow::Painter,
    viewport_info: ViewportInfo,
    app: Box<dyn NativeApp>,
    next_repaint: Option<Instant>,
    redraw_queued: bool,
    first_frame_shown: bool,
}

pub struct RustCloudRunner {
    cfg: NativeWindowConfig,
    factory: Option<AppFactory>,
    proxy: EventLoopProxy<RunnerEvent>,
    window_hidden: Arc<AtomicBool>,
    state: Option<ActiveRunner>,
    startup_error: Option<String>,
}

impl RustCloudRunner {
    fn enter_tray_mode(
        st: &mut ActiveRunner,
        hidden: &Arc<AtomicBool>,
        event_loop: &ActiveEventLoop,
    ) {
        if hidden.load(Ordering::Acquire) {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        hidden.store(true, Ordering::Release);
        st.next_repaint = None;
        st.redraw_queued = false;

        st.app.on_hide_to_tray(&st.egui_ctx, &st.gl_state.window);
        let delta = {
            let tex_mgr = st.egui_ctx.tex_manager();
            let mut tm = tex_mgr.write();
            tm.take_delta()
        };
        for id in delta.free {
            st.painter.free_texture(id);
        }
        unsafe {
            st.gl_state.gl.flush();
        }
        st.gl_state.window.set_visible(false);
        event_loop.set_control_flow(ControlFlow::Wait);

        #[cfg(target_os = "windows")]
        unsafe {
            use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            let _ = K32EmptyWorkingSet(GetCurrentProcess());
        }
    }

    fn restore_from_tray(st: &mut ActiveRunner, hidden: &Arc<AtomicBool>) {
        hidden.store(false, Ordering::Release);
        st.gl_state.window.set_visible(true);
        st.gl_state.window.focus_window();
        st.app.on_restore_from_tray();
        st.next_repaint = Some(Instant::now());
        if !st.redraw_queued {
            st.redraw_queued = true;
            st.gl_state.window.request_redraw();
        }
    }

    fn paint_frame(
        st: &mut ActiveRunner,
        hidden: &Arc<AtomicBool>,
        event_loop: &ActiveEventLoop,
    ) {
        st.redraw_queued = false;
        if hidden.load(Ordering::Acquire) {
            return;
        }
        if st.app.explicit_quit_requested() {
            st.app.on_exit();
            st.painter.destroy();
            event_loop.exit();
            return;
        }

        let win = &st.gl_state.window;
        egui_winit::update_viewport_info(&mut st.viewport_info, &st.egui_ctx, win, false);
        let raw_input = st.egui_winit.take_egui_input(win);

        let full_output = st.egui_ctx.run(raw_input, |ctx| {
            st.app.update(ctx, win);
        });

        let egui::FullOutput {
            platform_output,
            textures_delta,
            shapes,
            pixels_per_point,
            viewport_output,
        } = full_output;

        st.egui_winit.handle_platform_output(win, platform_output);

        let mut close_cmd = false;
        let mut cancel_close = false;
        let mut actions_requested: Vec<ActionRequested> = Vec::new();
        for (_, ViewportOutput { commands, .. }) in viewport_output {
            let mut filtered = Vec::with_capacity(commands.len());
            for cmd in commands {
                match cmd {
                    ViewportCommand::Close => close_cmd = true,
                    ViewportCommand::CancelClose => cancel_close = true,
                    other => filtered.push(other),
                }
            }
            egui_winit::process_viewport_commands(
                &st.egui_ctx,
                &mut st.viewport_info,
                filtered,
                win,
                &mut actions_requested,
            );
        }
        st.viewport_info.events.clear();

        for action in actions_requested {
            match action {
                ActionRequested::Cut => {
                    st.egui_winit.egui_input_mut().events.push(egui::Event::Cut);
                }
                ActionRequested::Copy => {
                    st.egui_winit.egui_input_mut().events.push(egui::Event::Copy);
                }
                ActionRequested::Paste => {
                    if let Some(text) = st.egui_winit.clipboard_text() {
                        let norm = text.replace("\r\n", "\n");
                        if !norm.is_empty() {
                            st.egui_winit
                                .egui_input_mut()
                                .events
                                .push(egui::Event::Paste(norm));
                        }
                    }
                }
                ActionRequested::Screenshot(user_data) => {
                    let dims: [u32; 2] = win.inner_size().into();
                    let image = st.painter.read_screen_rgba(dims);
                    st.egui_winit
                        .egui_input_mut()
                        .events
                        .push(egui::Event::Screenshot {
                            viewport_id: ViewportId::ROOT,
                            user_data,
                            image: Arc::new(image),
                        });
                }
            }
        }

        if st.app.take_hide_request()
            || (close_cmd
                && !cancel_close
                && st.app.should_close_to_tray()
                && !st.app.explicit_quit_requested())
        {
            for &id in &textures_delta.free {
                st.painter.free_texture(id);
            }
            Self::enter_tray_mode(st, hidden, event_loop);
            return;
        }

        if close_cmd && !cancel_close {
            for &id in &textures_delta.free {
                st.painter.free_texture(id);
            }
            st.app.on_exit();
            st.painter.destroy();
            event_loop.exit();
            return;
        }

        let dims: [u32; 2] = win.inner_size().into();
        if dims[0] > 0 && dims[1] > 0 && win.is_minimized() != Some(true) {
            let clipped = st.egui_ctx.tessellate(shapes, pixels_per_point);
            // Clear to transparent black so panel background alphas composite directly over desktop,
            // while opaque foreground text, icons, and artwork remain 100% solid.
            st.painter.clear(dims, [0.0, 0.0, 0.0, 0.0]);
            st.painter
                .paint_and_update_textures(dims, pixels_per_point, &clipped, &textures_delta);
            st.gl_state.swap_buffers();

            if !st.first_frame_shown {
                st.first_frame_shown = true;
                win.set_visible(true);
            }
        } else {
            for &id in &textures_delta.free {
                st.painter.free_texture(id);
            }
        }
    }
}

impl ApplicationHandler<RunnerEvent> for RustCloudRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let gl_state = match GlState::create(event_loop, &self.cfg) {
            Ok(s) => s,
            Err(err) => {
                self.startup_error = Some(err);
                event_loop.exit();
                return;
            }
        };

        let painter = match egui_glow::Painter::new(gl_state.gl.clone(), "", None, true) {
            Ok(p) => p,
            Err(err) => {
                self.startup_error = Some(format!("egui_glow::Painter::new failed: {err}"));
                event_loop.exit();
                return;
            }
        };

        let egui_ctx = egui::Context::default();
        let max_tex = painter.max_texture_side();
        let egui_winit = egui_winit::State::new(
            egui_ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(gl_state.window.scale_factor() as f32),
            event_loop.system_theme(),
            Some(max_tex),
        );

        let mut viewport_info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut viewport_info, &egui_ctx, &gl_state.window, true);
        let ppp = egui_winit::pixels_per_point(&egui_ctx, &gl_state.window);
        egui_ctx.input_mut(|i| {
            i.pixels_per_point = ppp;
            i.raw.viewports.insert(ViewportId::ROOT, viewport_info.clone());
        });

        let proxy_repaint = self.proxy.clone();
        let hidden_repaint = self.window_hidden.clone();
        egui_ctx.set_request_repaint_callback(move |info| {
            if !hidden_repaint.load(Ordering::Acquire) {
                let when = Instant::now() + info.delay;
                let _ = proxy_repaint.send_event(RunnerEvent::RequestRepaint(when));
            }
        });

        let tray_proxy = self.proxy.clone();
        let wake_tray: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tray_proxy.send_event(RunnerEvent::WakeFromTray);
        });

        let factory = self.factory.take().expect("AppFactory called once");
        let app = factory(&egui_ctx, &gl_state.window, wake_tray);

        // Clear framebuffer to transparent before showing to avoid any white flash.
        let init_dims: [u32; 2] = gl_state.window.inner_size().into();
        if init_dims[0] > 0 && init_dims[1] > 0 {
            painter.clear(init_dims, [0.0, 0.0, 0.0, 0.0]);
            gl_state.swap_buffers();
        }
        gl_state.window.set_visible(true);
        gl_state.window.request_redraw();

        self.state = Some(ActiveRunner {
            gl_state,
            egui_ctx,
            egui_winit,
            painter,
            viewport_info,
            app,
            next_repaint: Some(Instant::now()),
            redraw_queued: true,
            first_frame_shown: false,
        });
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        if self.window_hidden.load(Ordering::Acquire) {
            st.next_repaint = None;
            st.redraw_queued = false;
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            st.next_repaint = None;
            if !st.redraw_queued {
                st.redraw_queued = true;
                st.gl_state.window.request_redraw();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: RunnerEvent) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        match event {
            RunnerEvent::RequestRepaint(when) => {
                if self.window_hidden.load(Ordering::Acquire) {
                    return;
                }
                match st.next_repaint {
                    None => st.next_repaint = Some(when),
                    Some(prev) if when < prev => st.next_repaint = Some(when),
                    _ => {}
                }
            }
            RunnerEvent::WakeFromTray => {
                if st.app.explicit_quit_requested() {
                    st.app.on_exit();
                    st.painter.destroy();
                    event_loop.exit();
                    return;
                }
                if self.window_hidden.load(Ordering::Acquire) {
                    Self::restore_from_tray(st, &self.window_hidden);
                } else {
                    if st.gl_state.window.is_visible() == Some(false) {
                        st.gl_state.window.set_visible(true);
                    }
                    if st.gl_state.window.is_minimized() == Some(true) {
                        st.gl_state.window.set_minimized(false);
                    }
                    st.gl_state.window.focus_window();
                    // Always sync tray menu state ("Hide Window") even if Win32 already
                    // called SW_SHOW before this runner event arrived.
                    st.app.on_restore_from_tray();
                    st.next_repaint = Some(Instant::now());
                    if !st.redraw_queued {
                        st.redraw_queued = true;
                        st.gl_state.window.request_redraw();
                    }
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if self.window_hidden.load(Ordering::Acquire) {
            return;
        }
        if let DeviceEvent::MouseMotion { delta } = event {
            if let Some(st) = self.state.as_mut() {
                if st.gl_state.window.has_focus() {
                    st.egui_winit.on_mouse_motion(delta);
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(st) = self.state.as_mut() else {
            return;
        };

        if matches!(event, WindowEvent::Destroyed) {
            st.app.on_exit();
            st.painter.destroy();
            event_loop.exit();
            return;
        }

        if matches!(event, WindowEvent::CloseRequested) {
            if st.app.should_close_to_tray() && !st.app.explicit_quit_requested() {
                Self::enter_tray_mode(st, &self.window_hidden, event_loop);
            } else {
                st.app.on_exit();
                st.painter.destroy();
                event_loop.exit();
            }
            return;
        }

        if self.window_hidden.load(Ordering::Acquire) {
            return;
        }

        if let WindowEvent::Resized(size) = &event {
            st.gl_state.resize(*size);
        }

        if matches!(event, WindowEvent::Focused(true)) {
            st.app.on_focus_gained();
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            Self::paint_frame(st, &self.window_hidden, event_loop);
            return;
        }

        let resp = st.egui_winit.on_window_event(&st.gl_state.window, &event);
        if resp.repaint && st.gl_state.window.is_minimized() != Some(true) {
            st.next_repaint = Some(Instant::now());
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(st) = self.state.as_mut() else {
            return;
        };

        if st.app.explicit_quit_requested() {
            st.app.on_exit();
            st.painter.destroy();
            event_loop.exit();
            return;
        }

        if self.window_hidden.load(Ordering::Acquire)
            || st.gl_state.window.is_minimized() == Some(true)
        {
            st.next_repaint = None;
            st.redraw_queued = false;
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }

        if let Some(when) = st.next_repaint {
            let now = Instant::now();
            if when <= now {
                st.next_repaint = None;
                if !st.redraw_queued {
                    st.redraw_queued = true;
                    st.gl_state.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                let target = when.max(now + Duration::from_millis(16));
                event_loop.set_control_flow(ControlFlow::WaitUntil(target));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(mut st) = self.state.take() {
            st.app.on_exit();
            st.painter.destroy();
            st.gl_state.release_context();
        }
    }
}

pub fn run_native_app(
    cfg: NativeWindowConfig,
    window_hidden: Arc<AtomicBool>,
    factory: AppFactory,
) -> Result<(), String> {
    let event_loop = EventLoop::<RunnerEvent>::with_user_event()
        .build()
        .map_err(|e| format!("Failed to create event loop: {e}"))?;
    let proxy = event_loop.create_proxy();

    let mut runner = RustCloudRunner {
        cfg,
        factory: Some(factory),
        proxy,
        window_hidden,
        state: None,
        startup_error: None,
    };

    event_loop
        .run_app(&mut runner)
        .map_err(|e| format!("Event loop error: {e}"))?;

    if let Some(err) = runner.startup_error {
        return Err(err);
    }
    Ok(())
}
