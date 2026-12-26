//! SPIKE: the render thread of one surface.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use jni::objects::{JObject, JValue};
use jni::refs::Global;
use jni::{JavaVM, jni_sig, jni_str};
use winit::platform::android::activity::ndk::native_window::NativeWindow;
use winit::raw_window_handle::{AndroidDisplayHandle, HasWindowHandle as _, RawDisplayHandle};
use zalor_model::ConvId;

use super::{Msg, meter};
use crate::a11y_bridge::{self, Change};
use crate::app::WindowSpec;
use crate::ime_bridge::{self, ToJava};
use crate::lifecycle::Surface;
use crate::platform::system_config;
use crate::{SharedModel, UiApp, Waker};

pub(super) struct Setup {
    pub model: SharedModel,
    pub waker: Waker,
    pub window: NativeWindow,
    pub size: [u32; 2],
    pub density: f32,
    pub vm: JavaVM,
    pub view: Global<JObject<'static>>,
    pub tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    pub frames: Arc<AtomicU64>,
}

struct Gpu {
    state: egui_wgpu::RenderState,
    // Dropped before the window it draws into.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _window: NativeWindow,
}

#[expect(unsafe_code, reason = "a surface from a raw window handle")]
fn gpu(window: NativeWindow, size: [u32; 2]) -> Result<Gpu, String> {
    let mut options = eframe::WgpuConfiguration::default();
    options.surface.present_mode = wgpu::PresentMode::AutoVsync;
    let instance = pollster::block_on(options.wgpu_setup.new_instance());
    let raw_window_handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
    // SAFETY: the window is kept in `Gpu`, after the surface, so it outlives it.
    let surface = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle,
        })
    }
    .map_err(|e| e.to_string())?;
    let state = pollster::block_on(egui_wgpu::RenderState::create(
        &options,
        &instance,
        Some(&surface),
        egui_wgpu::RendererOptions::default(),
    ))
    .map_err(|e| e.to_string())?;
    let mut config = surface
        .get_default_config(&state.adapter, size[0], size[1])
        .ok_or("the adapter cannot present to the surface")?;
    config.format = state.target_format;
    config.present_mode = wgpu::PresentMode::AutoVsync;
    surface.configure(&state.device, &config);
    let info = state.adapter.get_info();
    log::info!("spike: adapter {} ({:?})", info.name, info.backend);
    Ok(Gpu {
        state,
        surface,
        config,
        _window: window,
    })
}

/// Calls a method of `SpikeHostView`; each of them only posts to the UI thread.
fn java(
    vm: &JavaVM,
    view: &Global<JObject<'static>>,
    call: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<()>,
) {
    let done = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        env.with_local_frame(32, |env| call(env, view.as_ref()))
    });
    if done.is_err() {
        log::warn!("spike: a call to the view failed");
    }
}

fn send_ime(
    env: &mut jni::Env<'_>,
    view: &JObject<'_>,
    command: &ToJava,
) -> jni::errors::Result<()> {
    match command {
        ToJava::Start {
            epoch,
            state,
            password,
            kind,
        } => {
            let text = env.new_string(&state.text)?;
            let (start, end) = state.utf16_selection();
            env.call_method(
                view,
                jni_str!("imeStart"),
                jni_sig!("(ILjava/lang/String;IIZI)V"),
                &[
                    JValue::Int(epoch.cast_signed()),
                    JValue::Object(&text),
                    JValue::Int(start),
                    JValue::Int(end),
                    JValue::Bool(*password),
                    JValue::Int(*kind as i32),
                ],
            )?;
        }
        ToJava::Select { epoch, state } => {
            let (start, end) = state.utf16_selection();
            env.call_method(
                view,
                jni_str!("imeSelect"),
                jni_sig!("(III)V"),
                &[
                    JValue::Int(epoch.cast_signed()),
                    JValue::Int(start),
                    JValue::Int(end),
                ],
            )?;
        }
        ToJava::Stop => {
            env.call_method(view, jni_str!("imeStop"), jni_sig!("()V"), &[])?;
        }
    }
    Ok(())
}

fn send_tree(
    env: &mut jni::Env<'_>,
    view: &JObject<'_>,
    change: &Change,
) -> jni::errors::Result<()> {
    let Some(snapshot) = &change.snapshot else {
        return Ok(());
    };
    let mut ints = Vec::with_capacity(snapshot.nodes.len() * 10);
    let mut words = Vec::with_capacity(snapshot.nodes.len() * 3);
    for n in &snapshot.nodes {
        ints.extend([n.id, n.parent, n.role, n.flags]);
        ints.extend(n.bounds);
        ints.extend(n.selection);
        words.extend([n.name.as_str(), n.text.as_str(), n.hint.as_str()]);
    }
    let array = env.new_int_array(ints.len())?;
    array.set_region(env, 0, &ints)?;
    let empty = env.new_string("")?;
    let strings = env.new_object_type_array::<jni::objects::JString>(words.len(), &empty)?;
    for (i, word) in words.iter().enumerate() {
        env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let word = env.new_string(word)?;
            strings.set_element(env, i, &word)
        })?;
    }
    env.call_method(
        view,
        jni_str!("a11yUpdate"),
        jni_sig!("([I[Ljava/lang/String;I)V"),
        &[
            JValue::Object(&array),
            JValue::Object(&strings),
            JValue::Int(snapshot.focus),
        ],
    )?;
    Ok(())
}

/// What the other window does to the state both share, seen from this one.
#[derive(Default)]
struct Shared {
    watched_lost: u64,
    apart_note: bool,
    active: Option<ConvId>,
}

pub(super) fn run(setup: Setup) {
    let Setup {
        model,
        waker,
        window,
        size,
        density,
        vm,
        view,
        tx,
        rx,
        frames,
    } = setup;
    let mut gpu = match gpu(window, size) {
        Ok(gpu) => gpu,
        Err(e) => {
            log::error!("spike: no renderer: {e}");
            // Stay, so that destroying joins a thread that is still reading.
            while !matches!(rx.recv(), Ok(Msg::Quit) | Err(_)) {}
            return;
        }
    };
    let ctx = egui::Context::default();
    let repaint = tx;
    ctx.set_request_repaint_callback(move |info| {
        let _ = repaint.send(Msg::Repaint(info.delay));
    });
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    ctx.add_plugin(crate::platform::typing::TypingOrder::default());
    if let Some(platform) = crate::platform::get() {
        ctx.add_plugin(crate::platform::RouteOutput(platform));
    }
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    let subscription = waker.subscribe(&ctx);
    let mut app = UiApp::with_surface(
        model.clone(),
        Surface::Root { can_hide: false },
        WindowSpec {
            title: "zalor spike".to_owned(),
            app_id: "zalor-spike".to_owned(),
        },
    );
    let started = Instant::now();
    let mut size = size;
    let mut events: Vec<egui::Event> = Vec::new();
    let mut ime = ime_bridge::Bridge::default();
    let mut a11y = a11y_bridge::Bridge::default();
    let mut reading = false;
    let mut asks = Vec::new();
    let mut fingers = 0_u32;
    let mut primary = None;
    let mut chat: Option<ConvId> = None;
    let mut next_chat = false;
    let mut shared = Shared::default();
    let mut due = Some(Instant::now());
    let mut logged = Instant::now();
    loop {
        let wait = due.map_or(Duration::from_secs(3600), |at| {
            at.saturating_duration_since(Instant::now())
        });
        let mut message = match rx.recv_timeout(wait) {
            Ok(message) => Some(message),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut quit = false;
        while let Some(msg) = message {
            let mut now = true;
            match msg {
                Msg::Quit => quit = true,
                Msg::Resize(w, h) => {
                    size = [w, h];
                    gpu.config.width = w;
                    gpu.config.height = h;
                    gpu.surface.configure(&gpu.state.device, &gpu.config);
                }
                Msg::Touch(kind, id, x, y) => {
                    let ppp = ctx.pixels_per_point();
                    let pos = egui::pos2(x / ppp, y / ppp);
                    touch(&mut events, &mut fingers, &mut primary, kind, id, pos);
                }
                Msg::Ime(from) => ime.receive(from),
                Msg::Reader(on) => {
                    reading = on;
                    if on {
                        ctx.enable_accesskit();
                    } else {
                        ctx.disable_accesskit();
                    }
                    a11y.forget();
                }
                Msg::Ask(id, ask, text) => asks.push((id, ask, text)),
                Msg::NextChat => next_chat = true,
                Msg::Repaint(delay) => {
                    now = false;
                    if let Some(at) = Instant::now().checked_add(delay) {
                        due = Some(due.map_or(at, |d| d.min(at)));
                    }
                }
            }
            if now {
                due = Some(Instant::now());
            }
            message = rx.try_recv().ok();
        }
        if quit {
            break;
        }
        if due.is_none_or(|at| at > Instant::now()) {
            continue;
        }
        due = None;
        let begin = Instant::now();
        let ppp = ctx.pixels_per_point();
        for (id, ask, text) in asks.drain(..) {
            events.extend(a11y.ask(id, ask, &text, ppp));
        }
        ime.before_frame(&mut events);
        let zoomed = density * ctx.zoom_factor();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32 / zoomed, size[1] as f32 / zoomed),
            )),
            max_texture_side: Some(gpu.state.device.limits().max_texture_dimension_2d as usize),
            time: Some(started.elapsed().as_secs_f64()),
            focused: true,
            events: std::mem::take(&mut events),
            ..egui::RawInput::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(density);
        let config = system_config::current();
        if let Some(system) = config {
            system_config::follow_theme(system, &mut input);
        }
        let mut lock_wait = Duration::ZERO;
        let output = ctx.run_ui(input, |ui| {
            let wait = Instant::now();
            let mut core = model.lock();
            lock_wait = wait.elapsed();
            if next_chat
                || chat
                    .as_ref()
                    .is_none_or(|c| core.state().conversation(c).is_none())
            {
                chat = pick(&core, chat.as_ref(), next_chat);
                next_chat = false;
                if let Some(conv) = &chat {
                    app.host_open(&mut core, conv);
                }
            }
            if let Some(conv) = &chat {
                app.host_frame(ui, &mut core, conv);
                watch(&mut core, conv, &mut shared);
            } else {
                ui.label("Waiting for the demo account to sign in...");
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        });
        if ctx.input(egui::InputState::any_touches) {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if let Some(system) = config {
            system_config::follow_font_scale(&ctx, system);
        }
        let egui::FullOutput {
            mut platform_output,
            textures_delta,
            shapes,
            pixels_per_point,
            viewport_output,
        } = output;
        let wanted = platform_output.ime.take();
        let command = ime.after_frame(&ctx, wanted.as_ref());
        let tapped = wanted.as_ref().is_some_and(|w| {
            ctx.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer.interact_pos().is_some_and(|p| w.rect.contains(p))
            })
        });
        if let Some(command) = &command {
            java(&vm, &view, |env, view| send_ime(env, view, command));
        } else if tapped {
            java(&vm, &view, |env, view| {
                env.call_method(view, jni_str!("imeShow"), jni_sig!("()V"), &[])?;
                Ok(())
            });
        }
        if ime.has_pending() {
            ctx.request_repaint();
        }
        if reading && let Some(update) = &platform_output.accesskit_update {
            let change = a11y.update(update);
            if change.snapshot.is_some() {
                java(&vm, &view, |env, view| send_tree(env, view, &change));
            }
        }
        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                gpu.state.renderer.write().update_texture(
                    &gpu.state.device,
                    &gpu.state.queue,
                    *id,
                    delta,
                );
            }
        }
        let jobs = ctx.tessellate(shapes, pixels_per_point);
        let work = begin.elapsed().saturating_sub(lock_wait).as_secs_f32() * 1000.0;
        match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                draw(&gpu, frame, &jobs, size, pixels_per_point, &ctx);
                meter::HOST.frame(Some(work + lock_wait.as_secs_f32() * 1000.0));
                frames.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                gpu.surface.configure(&gpu.state.device, &gpu.config);
                due = Some(Instant::now() + Duration::from_millis(16));
            }
        }
        for id in &textures_delta.free {
            gpu.state.renderer.write().free_texture(id);
        }
        if let Some(root) = viewport_output.get(&egui::ViewportId::ROOT)
            && let Some(at) = Instant::now().checked_add(root.repaint_delay)
        {
            due = Some(due.map_or(at, |d| d.min(at)));
        }
        if lock_wait > Duration::from_millis(8) {
            log::info!("spike: waited {lock_wait:?} for the model lock");
        }
        if logged.elapsed() > Duration::from_secs(2) {
            logged = Instant::now();
            log::info!("spike: main: {}", meter::MAIN.line(super::period_ms()));
            log::info!("spike: host: {}", meter::HOST.line(super::period_ms()));
        }
    }
    waker.unsubscribe(subscription);
    {
        let mut core = model.lock();
        core.set_watched(None);
    }
    drop(app);
}

fn pick(core: &crate::model::ModelCore, now: Option<&ConvId>, next: bool) -> Option<ConvId> {
    let state = core.state();
    let all: Vec<ConvId> = state
        .conversations()
        .filter(|c| !state.is_hidden(&c.id))
        .map(|c| c.id.clone())
        .collect();
    if next && let Some(at) = now.and_then(|n| all.iter().position(|c| c == n)) {
        return all.get((at + 1) % all.len()).cloned();
    }
    state
        .active()
        .filter(|c| !state.is_hidden(c))
        .cloned()
        .or_else(|| all.first().cloned())
}

/// Logs where one-window assumptions break, and marks this chat as looked at.
fn watch(core: &mut crate::model::ModelCore, conv: &ConvId, shared: &mut Shared) {
    if core.watched() != Some(conv) {
        if shared.watched_lost.is_multiple_of(100) {
            log::warn!(
                "spike/shared: the surface's chat is not the watched one (cleared {} times; the \
                 main window sets watched=None each pass, or nobody set it yet)",
                shared.watched_lost
            );
        }
        shared.watched_lost += 1;
        core.set_watched(Some(conv.clone()));
        core.state_mut().set_shown_apart(vec![conv.clone()]);
        if !shared.apart_note {
            shared.apart_note = true;
            log::warn!("spike/shared: shown_apart is overwritten by each main window pass");
        }
    }
    let active = core.state().active().cloned();
    if active != shared.active {
        if active.as_ref() == Some(conv) {
            log::warn!(
                "spike/shared: the same chat is open in both: two composers, two drafts, two \
                 scroll positions"
            );
        }
        shared.active = active;
    }
}

/// As `egui-winit` turns a touch into egui's events: the first finger is also the pointer.
fn touch(
    events: &mut Vec<egui::Event>,
    fingers: &mut u32,
    primary: &mut Option<i32>,
    kind: i32,
    id: i32,
    pos: egui::Pos2,
) {
    let phase = match kind {
        0 => egui::TouchPhase::Start,
        1 => egui::TouchPhase::Move,
        2 => egui::TouchPhase::End,
        _ => egui::TouchPhase::Cancel,
    };
    events.push(egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(u64::from(id.unsigned_abs())),
        phase,
        pos,
        force: None,
    });
    if kind == 0 {
        if *fingers == 0 {
            *primary = Some(id);
        }
        *fingers += 1;
    }
    let first = *primary == Some(id);
    if kind >= 2 {
        *fingers = fingers.saturating_sub(1);
        if first {
            *primary = None;
        }
    }
    if !first {
        return;
    }
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    match kind {
        0 => events.extend([egui::Event::PointerMoved(pos), button(true)]),
        1 => events.push(egui::Event::PointerMoved(pos)),
        2 => events.extend([button(false), egui::Event::PointerGone]),
        _ => events.push(egui::Event::PointerGone),
    }
}

fn draw(
    gpu: &Gpu,
    frame: wgpu::SurfaceTexture,
    jobs: &[egui::ClippedPrimitive],
    size: [u32; 2],
    pixels_per_point: f32,
    ctx: &egui::Context,
) {
    let state = &gpu.state;
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: size,
        pixels_per_point,
    };
    let mut encoder = state
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let extra = state.renderer.write().update_buffers(
        &state.device,
        &state.queue,
        &mut encoder,
        jobs,
        &screen,
    );
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    {
        let [r, g, b, a] = ctx
            .global_style()
            .visuals
            .panel_fill
            .to_normalized_gamma_f32();
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("zalor-surface"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(r),
                        g: f64::from(g),
                        b: f64::from(b),
                        a: f64::from(a),
                    }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        state
            .renderer
            .read()
            .render(&mut pass.forget_lifetime(), jobs, &screen);
    }
    state
        .queue
        .submit(extra.into_iter().chain(std::iter::once(encoder.finish())));
    state.queue.present(frame);
}
