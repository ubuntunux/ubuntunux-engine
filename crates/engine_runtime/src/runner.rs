use crate::clock::{FixedTimestepClock, monotonic_now};
use crate::runner_pipelined::run_pipelined_two_frame_ring;
use crate::runner_types::{
    ExecutionThreadingMode, InputEvent, LoopConfig, RuntimeApp, RuntimeError, RuntimeKey,
    map_keycode,
};
use crate::shutdown::{LifecyclePhase, RunMode, RunSummary, ShutdownController, ShutdownReason};
use engine_render::{RenderError, ShaderBinaryPair, VkRenderer};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Window, WindowId};

/// Runs the fixed-timestep engine execution loop with deterministic lifecycle
/// transitions (`Initializing -> Running -> Draining -> ShuttingDown -> Terminated`).
pub fn run_engine_loop(
    config: LoopConfig,
    shaders: ShaderBinaryPair,
    app: &mut dyn RuntimeApp,
) -> Result<RunSummary, RuntimeError> {
    let shutdown = ShutdownController::new();
    if config.install_signal_handler {
        shutdown.install_os_signal_handler();
    }
    match config.mode {
        RunMode::Headless
            if config.threading_mode == ExecutionThreadingMode::PipelinedTwoFrameRing =>
        {
            let max_frames = config.max_frames.unwrap_or(60);
            let aspect =
                (config.renderer.width.max(1) as f32) / (config.renderer.height.max(1) as f32);
            let dt = config.fixed_dt_sec as f32;
            let start = monotonic_now();
            let rep = run_pipelined_two_frame_ring(
                &config,
                shaders,
                max_frames,
                |_| Ok(()),
                |_, _, _| {
                    app.on_fixed_tick(dt, aspect, &shutdown);
                    app.extract_frame(1.0)
                },
            )?;
            let summary = crate::runner_types::build_summary(
                RunMode::Headless,
                rep.device_name,
                shutdown
                    .reason()
                    .unwrap_or(ShutdownReason::MaxFramesReached),
                rep.frames_rendered,
                rep.ticks_simulated,
                start.elapsed().as_secs_f64(),
                rep.total_gpu_ms,
                rep.vvl_errors,
                rep.vvl_warnings,
                vec![
                    LifecyclePhase::Initializing,
                    LifecyclePhase::Running,
                    LifecyclePhase::Draining,
                    LifecyclePhase::ShuttingDown,
                    LifecyclePhase::Terminated,
                ],
            );
            app.on_shutdown(&summary);
            Ok(summary)
        }
        RunMode::Headless => run_headless_loop(config, shaders, shutdown, app),
        RunMode::Windowed => run_windowed_loop(config, shaders, shutdown, app),
    }
}

fn run_headless_loop(
    config: LoopConfig,
    shaders: ShaderBinaryPair,
    shutdown: ShutdownController,
    app: &mut dyn RuntimeApp,
) -> Result<RunSummary, RuntimeError> {
    let mut trace = vec![LifecyclePhase::Initializing];
    let mut renderer = VkRenderer::new_headless(&config.renderer, &shaders)?;
    let device_name = renderer.device_name().to_owned();
    if let Err(err) = app.on_init(&mut renderer) {
        renderer.shutdown();
        return Err(err);
    }

    trace.push(LifecyclePhase::Running);
    let aspect = (config.renderer.width.max(1) as f32) / (config.renderer.height.max(1) as f32);
    let dt_sec = config.fixed_dt_sec as f32;
    let start = monotonic_now();
    let mut total_frames = 0u64;
    let mut total_ticks = 0u64;
    let mut gpu_ms_sum = 0.0f64;

    loop {
        if shutdown.is_requested() {
            break;
        }
        if let Some(max_d) = config.max_duration_sec
            && start.elapsed().as_secs_f64() >= max_d
        {
            shutdown.request(ShutdownReason::MaxDurationReached);
            break;
        }
        if let Some(max_f) = config.max_frames
            && total_frames >= max_f
        {
            shutdown.request(ShutdownReason::MaxFramesReached);
            break;
        }
        if let Some(max_t) = config.max_ticks
            && total_ticks >= max_t
        {
            shutdown.request(ShutdownReason::MaxTicksReached);
            break;
        }

        if let Some(bridge) = &config.hot_reload_bridge {
            for ev in bridge.drain_events() {
                app.on_hot_reload(&ev, &mut renderer);
            }
        }
        app.on_fixed_tick(dt_sec, aspect, &shutdown);
        total_ticks += 1;

        if shutdown.is_requested() {
            app.on_pre_render(&mut renderer);
            let packet = app.extract_frame(1.0);
            if let Ok((_, result)) = renderer.render_offscreen_lookdev(&packet) {
                gpu_ms_sum += result.telemetry.total_gpu_ms;
                total_frames += 1;
                app.on_frame_rendered(Some(result));
            }
            break;
        }

        app.on_pre_render(&mut renderer);
        let packet = app.extract_frame(1.0);
        let (_, result) = renderer.render_offscreen_lookdev(&packet)?;
        gpu_ms_sum += result.telemetry.total_gpu_ms;
        total_frames += 1;
        app.on_frame_rendered(Some(result));
    }

    trace.push(LifecyclePhase::Draining);
    let elapsed_sec = start.elapsed().as_secs_f64();
    let (validation_errors, validation_warnings) = renderer.validation_counts();
    trace.push(LifecyclePhase::ShuttingDown);

    let mut summary = crate::runner_types::build_summary(
        RunMode::Headless,
        device_name,
        shutdown
            .reason()
            .unwrap_or(ShutdownReason::MaxFramesReached),
        total_frames,
        total_ticks,
        elapsed_sec,
        gpu_ms_sum,
        validation_errors,
        validation_warnings,
        trace,
    );
    summary.lifecycle_trace.push(LifecyclePhase::Terminated);
    app.on_shutdown(&summary);
    renderer.shutdown();
    Ok(summary)
}

struct WindowedHost<'a> {
    config: LoopConfig,
    shaders: ShaderBinaryPair,
    shutdown: ShutdownController,
    app: &'a mut dyn RuntimeApp,
    window: Option<Arc<Window>>,
    renderer: Option<VkRenderer>,
    device_name: String,
    clock: FixedTimestepClock,
    start_instant: std::time::Instant,
    last_frame_instant: std::time::Instant,
    total_frames: u64,
    total_ticks: u64,
    gpu_ms_sum: f64,
    validation_errors: u32,
    validation_warnings: u32,
    width: u32,
    height: u32,
    alt_held: bool,
    trace: Vec<LifecyclePhase>,
    fatal_error: Option<RuntimeError>,
    finalized: bool,
}

impl WindowedHost<'_> {
    fn check_limits(&self) -> bool {
        if self.shutdown.is_requested() {
            return true;
        }
        if let Some(max_d) = self.config.max_duration_sec
            && self.start_instant.elapsed().as_secs_f64() >= max_d
        {
            self.shutdown.request(ShutdownReason::MaxDurationReached);
            return true;
        }
        if let Some(max_f) = self.config.max_frames
            && self.total_frames >= max_f
        {
            self.shutdown.request(ShutdownReason::MaxFramesReached);
            return true;
        }
        if let Some(max_t) = self.config.max_ticks
            && self.total_ticks >= max_t
        {
            self.shutdown.request(ShutdownReason::MaxTicksReached);
            return true;
        }
        false
    }

    fn finalize_shutdown(&mut self) -> RunSummary {
        if !self.finalized {
            self.finalized = true;
            self.trace.push(LifecyclePhase::Draining);
            self.trace.push(LifecyclePhase::ShuttingDown);
            if let Some(renderer) = self.renderer.as_ref() {
                let (e, w) = renderer.validation_counts();
                self.validation_errors = e;
                self.validation_warnings = w;
            }
            let elapsed_sec = self.start_instant.elapsed().as_secs_f64();
            let reason = self
                .shutdown
                .reason()
                .unwrap_or(ShutdownReason::WindowClosed);
            let mut summary = crate::runner_types::build_summary(
                RunMode::Windowed,
                self.device_name.clone(),
                reason,
                self.total_frames,
                self.total_ticks,
                elapsed_sec,
                self.gpu_ms_sum,
                self.validation_errors,
                self.validation_warnings,
                self.trace.clone(),
            );
            summary.lifecycle_trace.push(LifecyclePhase::Terminated);
            self.app.on_shutdown(&summary);

            // CRITICAL: destroy and drop VkRenderer (Swapchain + SurfaceKHR) BEFORE Window!
            if let Some(mut renderer) = self.renderer.take() {
                renderer.shutdown();
            }
            self.window = None;
            self.trace = summary.lifecycle_trace.clone();
            return summary;
        }
        let elapsed_sec = self.start_instant.elapsed().as_secs_f64();
        crate::runner_types::build_summary(
            RunMode::Windowed,
            self.device_name.clone(),
            self.shutdown
                .reason()
                .unwrap_or(ShutdownReason::WindowClosed),
            self.total_frames,
            self.total_ticks,
            elapsed_sec,
            self.gpu_ms_sum,
            self.validation_errors,
            self.validation_warnings,
            self.trace.clone(),
        )
    }
}

impl ApplicationHandler for WindowedHost<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() || self.fatal_error.is_some() {
            return;
        }
        let attrs = crate::display::configure_window_attributes(
            self.config.title.clone(),
            event_loop,
            &self.config.display,
        );
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                self.fatal_error = Some(RuntimeError::Window(err.to_string()));
                self.shutdown.request(ShutdownReason::FatalError {
                    detail: err.to_string(),
                });
                event_loop.exit();
                return;
            }
        };
        crate::display::apply_window_mode(&window, event_loop, &self.config.display);

        let size = window.inner_size();
        self.width = size.width.max(1);
        self.height = size.height.max(1);
        let mut r_cfg = self.config.renderer.clone();
        r_cfg.width = self.width;
        r_cfg.height = self.height;

        let display_h = window.display_handle().map(|h| h.as_raw());
        let window_h = window.window_handle().map(|h| h.as_raw());
        let (dh, wh) = match (display_h, window_h) {
            (Ok(d), Ok(w)) => (d, w),
            (Err(e), _) | (_, Err(e)) => {
                self.fatal_error = Some(RuntimeError::Window(e.to_string()));
                event_loop.exit();
                return;
            }
        };

        let mut renderer = match VkRenderer::new_for_window(&r_cfg, &self.shaders, dh, wh) {
            Ok(r) => r,
            Err(err) => {
                self.fatal_error = Some(RuntimeError::Render(err));
                event_loop.exit();
                return;
            }
        };
        self.device_name = renderer.device_name().to_owned();
        if let Err(err) = self.app.on_init(&mut renderer) {
            renderer.shutdown();
            self.fatal_error = Some(err);
            event_loop.exit();
            return;
        }

        self.app.on_resize(self.width, self.height);
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_instant = monotonic_now();
        self.last_frame_instant = self.start_instant;
        self.trace.push(LifecyclePhase::Running);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.shutdown.request(ShutdownReason::WindowClosed);
                event_loop.exit();
            }
            WindowEvent::Focused(_)
            | WindowEvent::KeyboardInput { .. }
            | WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
                if self.config.ignore_os_input => {}
            WindowEvent::Focused(focused) => {
                self.app
                    .on_input(InputEvent::FocusChanged { focused }, &self.shutdown);
            }
            WindowEvent::KeyboardInput { event: key_ev, .. } => {
                let pressed = key_ev.state == ElementState::Pressed;
                if pressed && let Some(text) = key_ev.text.as_deref() {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            self.app
                                .on_input(InputEvent::TextInput { ch }, &self.shutdown);
                        }
                    }
                }
                if !key_ev.repeat
                    && let PhysicalKey::Code(code) = key_ev.physical_key
                    && let Some(key) = map_keycode(code)
                {
                    if matches!(key, RuntimeKey::AltLeft | RuntimeKey::AltRight) {
                        self.alt_held = pressed;
                    }
                    if pressed
                        && (key == RuntimeKey::F11 || (self.alt_held && key == RuntimeKey::Enter))
                        && let Some(window) = self.window.as_ref()
                    {
                        crate::display::toggle_borderless_windowed(
                            window,
                            event_loop,
                            &mut self.config.display,
                        );
                        return;
                    }
                    self.app
                        .on_input(InputEvent::Key { key, pressed }, &self.shutdown);
                    if self.shutdown.is_requested() {
                        event_loop.exit();
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.app.on_input(
                    InputEvent::CursorMoved {
                        x: position.x as f32,
                        y: position.y as f32,
                    },
                    &self.shutdown,
                );
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let code = match button {
                    winit::event::MouseButton::Left => 0,
                    winit::event::MouseButton::Right => 1,
                    winit::event::MouseButton::Middle => 2,
                    _ => return,
                };
                self.app.on_input(
                    InputEvent::MouseButton {
                        button: code,
                        pressed: state == ElementState::Pressed,
                    },
                    &self.shutdown,
                );
                if self.shutdown.is_requested() {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width == 0 || new_size.height == 0 {
                    return;
                }
                self.width = new_size.width;
                self.height = new_size.height;
                self.app.on_resize(self.width, self.height);
                self.app.on_input(
                    InputEvent::Resized {
                        width: self.width,
                        height: self.height,
                    },
                    &self.shutdown,
                );
                if let Some(renderer) = self.renderer.as_mut()
                    && let Err(err) = renderer.resize_window(self.width, self.height)
                {
                    self.fatal_error = Some(RuntimeError::Render(err));
                    event_loop.exit();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.check_limits() {
                    event_loop.exit();
                    return;
                }
                let now = monotonic_now();
                let dt = (now - self.last_frame_instant).as_secs_f64();
                self.last_frame_instant = now;
                let steps = self.clock.accumulate(dt);
                let aspect = (self.width.max(1) as f32) / (self.height.max(1) as f32);
                let fixed_dt = self.clock.fixed_dt_sec() as f32;

                for _ in 0..steps {
                    self.app.on_fixed_tick(fixed_dt, aspect, &self.shutdown);
                    self.total_ticks += 1;
                    if self.shutdown.is_requested() {
                        break;
                    }
                }
                if let Some(bridge) = &self.config.hot_reload_bridge
                    && let Some(renderer) = self.renderer.as_mut()
                {
                    for ev in bridge.drain_events() {
                        self.app.on_hot_reload(&ev, renderer);
                    }
                }
                if let Some(renderer) = self.renderer.as_mut() {
                    self.app.on_pre_render(renderer);
                }
                let packet = self.app.extract_frame(self.clock.alpha());
                let Some(renderer) = self.renderer.as_mut() else {
                    return;
                };
                match renderer.render_to_window(&packet) {
                    Ok(metrics) => {
                        self.total_frames += 1;
                        self.gpu_ms_sum += metrics.gpu_ms;
                        self.app.on_frame_rendered(None);
                        if metrics.resized_needed {
                            let _ = renderer.resize_window(self.width, self.height);
                        }
                    }
                    Err(RenderError::SwapchainOutOfDate) => {
                        let _ = renderer.resize_window(self.width, self.height);
                    }
                    Err(err) => {
                        self.fatal_error = Some(RuntimeError::Render(err));
                        event_loop.exit();
                        return;
                    }
                }
                if self.check_limits() {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if self.config.ignore_os_input {
            return;
        }
        if let winit::event::DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            self.app.on_input(
                InputEvent::MouseDelta {
                    dx: dx as f32,
                    dy: dy as f32,
                },
                &self.shutdown,
            );
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.check_limits() {
            event_loop.exit();
            return;
        }
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let _ = self.finalize_shutdown();
    }
}

fn run_windowed_loop(
    config: LoopConfig,
    shaders: ShaderBinaryPair,
    shutdown: ShutdownController,
    app: &mut dyn RuntimeApp,
) -> Result<RunSummary, RuntimeError> {
    let mut event_loop = EventLoop::new().map_err(|err| RuntimeError::Window(err.to_string()))?;
    let now = monotonic_now();
    let width = config.renderer.width.max(1);
    let height = config.renderer.height.max(1);
    let clock = FixedTimestepClock::new(config.fixed_dt_sec, config.max_fixed_steps_per_frame);
    let mut host = WindowedHost {
        config,
        shaders,
        shutdown,
        app,
        window: None,
        renderer: None,
        device_name: "unknown".to_owned(),
        clock,
        start_instant: now,
        last_frame_instant: now,
        total_frames: 0,
        total_ticks: 0,
        gpu_ms_sum: 0.0,
        validation_errors: 0,
        validation_warnings: 0,
        width,
        height,
        alt_held: false,
        trace: vec![LifecyclePhase::Initializing],
        fatal_error: None,
        finalized: false,
    };

    if let Err(err) = event_loop.run_app_on_demand(&mut host) {
        let _ = host.finalize_shutdown();
        return Err(RuntimeError::Window(err.to_string()));
    }
    let summary = host.finalize_shutdown();
    if let Some(err) = host.fatal_error {
        return Err(err);
    }
    Ok(summary)
}
