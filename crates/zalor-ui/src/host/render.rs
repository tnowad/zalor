//! The render thread of the surfaces: one for all, with one graphics device. It is started with
//! the first surface and then waits, at no cost, until there is something to do.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use winit::platform::android::activity::ndk::native_window::NativeWindow;
use winit::raw_window_handle::{AndroidDisplayHandle, HasWindowHandle as _, RawDisplayHandle};
use zalor_model::ConvId;

use super::HostPrefs;
use super::recover::{self, Next, Present};
use super::session::{Geometry, Session, SurfaceInput, SurfaceSink};
use crate::{SharedModel, Waker};

/// The graphics device went away.
static DEVICE_LOST: AtomicBool = AtomicBool::new(false);

/// How long the view's thread waits for its window to be let go.
const DETACH_LIMIT: Duration = Duration::from_secs(2);

enum Msg {
    Open {
        id: u64,
        conv: ConvId,
        account: Option<String>,
        window: bool,
        sink: Box<dyn SurfaceSink>,
    },
    Attach(u64, NativeWindow, Geometry),
    Resize(u64, Geometry),
    Detach(u64, Sender<()>),
    Input(u64, SurfaceInput),
    Close(u64),
    /// The system is short of memory.
    Trim,
    Repaint(u64, Duration),
    /// The model, the lock or the settings changed.
    Wake,
}

static CLIENT: Mutex<Option<(SharedModel, Waker)>> = Mutex::new(None);
static SENDER: OnceLock<Option<Sender<Msg>>> = OnceLock::new();

fn client() -> Option<(SharedModel, Waker)> {
    CLIENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// What surfaces draw, and where their wishes for the main window go. The app says it once,
/// when its runtime starts: with a window or with none.
pub fn set_client(model: SharedModel, waker: &Waker) {
    super::handoff::attach(&model);
    waker.also(super::poke);
    *CLIENT.lock().unwrap_or_else(PoisonError::into_inner) = Some((model, waker.clone()));
}

fn sender() -> Option<&'static Sender<Msg>> {
    SENDER
        .get_or_init(|| {
            let (tx, rx) = channel();
            let back = tx.clone();
            let spawned = std::thread::Builder::new()
                .name("zalor-surface".into())
                .spawn(move || run(&rx, &back));
            match spawned {
                Ok(_) => {
                    let poke = tx.clone();
                    let _ = super::POKE.set(Box::new(move || {
                        let _ = poke.send(Msg::Wake);
                    }));
                    Some(tx)
                }
                Err(e) => {
                    log::error!("surface: no render thread: {e}");
                    None
                }
            }
        })
        .as_ref()
}

fn send(msg: Msg) {
    if let Some(tx) = SENDER.get().and_then(Option::as_ref) {
        let _ = tx.send(msg);
    }
}

/// The user asked for the plain view in bubbles.
pub fn simple_bubble() -> bool {
    HostPrefs::shared()
        .read()
        .is_some_and(|(_, settings)| settings.notify.simple_bubble)
}

/// Whether `account`'s chat `conv` may not be shown at all: hidden, locked, or another account's.
/// False where this process does not know.
pub fn refused(conv: &str, account: &str) -> bool {
    let Some((model, _)) = client() else {
        return false;
    };
    let Some((_, settings)) = HostPrefs::shared().read() else {
        return false;
    };
    let may = super::core::may_show(model.lock().state(), &settings, &ConvId::new(conv), true);
    match may {
        Ok(user) => user != account,
        Err(why) => why.closes(),
    }
}

/// A surface for `conv`, or nothing: then something else is to be shown.
/// `window`: a chat window of the app, which a set app lock does not forbid.
pub fn open(
    conv: &str,
    account: Option<&str>,
    window: bool,
    sink: Box<dyn SurfaceSink>,
) -> Option<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let Some((model, _)) = client() else {
        log::info!("surface: not offered, no client in this process");
        return None;
    };
    let prefs = HostPrefs::shared();
    let Some((_, settings)) = prefs.read() else {
        log::info!("surface: not offered, no settings yet");
        return None;
    };
    let conv = ConvId::new(conv);
    let refused = match super::core::may_show(model.lock().state(), &settings, &conv, window) {
        Ok(user) => account
            .is_some_and(|wanted| wanted != user)
            .then_some(super::Blocked::AccountGone),
        Err(why) => Some(why),
    };
    if let Some(why) = refused.filter(|why| why.closes()) {
        log::info!("surface: not offered: {why:?}");
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Some(account) = account.filter(|_| window) {
        super::windows::holds(id, account, &conv);
    }
    let msg = Msg::Open {
        id,
        conv,
        account: account.map(str::to_owned),
        window,
        sink,
    };
    sender()?.send(msg).ok()?;
    log::info!("surface {id}: opened");
    Some(id)
}

pub fn attach(id: u64, window: NativeWindow, geometry: Geometry) {
    send(Msg::Attach(id, window, geometry));
}

pub fn resize(id: u64, geometry: Geometry) {
    send(Msg::Resize(id, geometry));
}

/// Returns once the window is let go: the platform destroys it next.
pub fn detach(id: u64) {
    let (done, waited) = channel();
    send(Msg::Detach(id, done));
    if waited.recv_timeout(DETACH_LIMIT) == Err(RecvTimeoutError::Timeout) {
        log::error!("surface {id}: the window was not let go in time");
    }
}

pub fn input(id: u64, input: SurfaceInput) {
    send(Msg::Input(id, input));
}

pub fn close(id: u64) {
    super::windows::dropped(id);
    send(Msg::Close(id));
}

/// The system is short of memory: pictures not on screen are given back.
pub fn trim() {
    send(Msg::Trim);
}

struct Painted {
    // Dropped before the window it draws into.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _window: NativeWindow,
}

struct Slot {
    session: Session,
    sink: Box<dyn SurfaceSink>,
    /// Kept while detached: it holds the context's textures.
    renderer: Option<egui_wgpu::Renderer>,
    painted: Option<Painted>,
    geometry: Geometry,
    due: Option<Instant>,
    frames: u64,
    /// Presents that failed in a row.
    failures: u32,
    /// Held back until then after a failure, whatever asks for a frame.
    not_before: Option<Instant>,
}

#[derive(Default)]
struct Gpu {
    instance: Option<wgpu::Instance>,
    state: Option<egui_wgpu::RenderState>,
}

impl Gpu {
    /// A wgpu surface on `window`; the device is made with the first.
    #[expect(unsafe_code, reason = "a surface from a raw window handle")]
    fn surface(&mut self, window: NativeWindow, geometry: Geometry) -> Result<Painted, String> {
        let mut options = eframe::WgpuConfiguration::default();
        options.surface.present_mode = wgpu::PresentMode::AutoVsync;
        let instance = self
            .instance
            .get_or_insert_with(|| pollster::block_on(options.wgpu_setup.new_instance()));
        let raw_window_handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        // SAFETY: the window is kept in `Painted`, after the surface, so it outlives it.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
                raw_window_handle,
            })
        }
        .map_err(|e| e.to_string())?;
        if self.state.is_none() {
            let state = pollster::block_on(egui_wgpu::RenderState::create(
                &options,
                instance,
                Some(&surface),
                egui_wgpu::RendererOptions::default(),
            ))
            .map_err(|e| e.to_string())?;
            let info = state.adapter.get_info();
            log::info!("surface: adapter {} ({:?})", info.name, info.backend);
            state.device.set_device_lost_callback(|reason, _| {
                if reason != wgpu::DeviceLostReason::Destroyed {
                    DEVICE_LOST.store(true, Ordering::SeqCst);
                    super::poke();
                }
            });
            self.state = Some(state);
        }
        let state = self.state.as_ref().ok_or("no device")?;
        let mut config = surface
            .get_default_config(&state.adapter, geometry.width, geometry.height)
            .ok_or("the adapter cannot present to the surface")?;
        config.format = state.target_format;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&state.device, &config);
        Ok(Painted {
            surface,
            config,
            _window: window,
        })
    }
}

fn run(rx: &Receiver<Msg>, tx: &Sender<Msg>) {
    let mut gpu = Gpu::default();
    let mut slots: HashMap<u64, Slot> = HashMap::new();
    loop {
        let next = slots
            .values()
            .filter(|s| s.painted.is_some())
            .filter_map(|s| recover::draw_at(s.due, s.not_before))
            .min();
        let message = match next {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let mut message = match message {
            Ok(message) => Some(message),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Some(msg) = message {
            handle(&mut gpu, &mut slots, tx, msg);
            message = rx.try_recv().ok();
        }
        let now = Instant::now();
        let due: Vec<u64> = slots
            .iter()
            .filter(|(_, s)| {
                s.painted.is_some()
                    && recover::draw_at(s.due, s.not_before).is_some_and(|at| at <= now)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            let Some(slot) = slots.get_mut(&id) else {
                continue;
            };
            slot.due = None;
            // What the frame swaps must be swapped back should it panic.
            let before = client().map(|(model, _)| {
                let active = model.lock().state().active().cloned();
                (model, active)
            });
            match zalo_redact::catching(AssertUnwindSafe(|| draw(&gpu, id, slot))) {
                Ok(true) => {}
                Ok(false) => {
                    log::error!("surface {id}: cannot present");
                    slot.sink.failed();
                    slots.remove(&id);
                }
                Err(_) => {
                    log::error!("surface {id}: drawing failed");
                    if let Some((model, active)) = before {
                        model.lock().state_mut().swap_active(active);
                    }
                    slot.sink.failed();
                    slots.remove(&id);
                }
            }
        }
        if DEVICE_LOST.swap(false, Ordering::SeqCst) {
            // Every surface and texture was of this device. The next one opened makes a new one.
            log::error!("surface: the graphics device is unusable");
            for slot in slots.values_mut() {
                slot.sink.failed();
            }
            slots.clear();
            gpu = Gpu::default();
        }
    }
}

fn handle(gpu: &mut Gpu, slots: &mut HashMap<u64, Slot>, tx: &Sender<Msg>, msg: Msg) {
    match msg {
        Msg::Open {
            id,
            conv,
            account,
            window,
            sink,
        } => {
            let Some((model, _)) = client() else {
                return;
            };
            let mut session = Session::new(model, conv, account, HostPrefs::shared());
            if window {
                session.set_window();
            }
            let repaint = tx.clone();
            session.ctx().set_request_repaint_callback(move |info| {
                let _ = repaint.send(Msg::Repaint(id, info.delay));
            });
            if let Some(platform) = crate::platform::get() {
                session
                    .ctx()
                    .add_plugin(crate::platform::RouteOutput(platform));
            }
            let geometry = Geometry {
                width: 1,
                height: 1,
                density: 1.0,
                screen: (0, 0),
            };
            slots.insert(
                id,
                Slot {
                    session,
                    sink,
                    renderer: None,
                    painted: None,
                    geometry,
                    due: None,
                    frames: 0,
                    failures: 0,
                    not_before: None,
                },
            );
        }
        Msg::Attach(id, window, geometry) => guarded(slots, id, |slot| {
            attach_window(gpu, id, slot, window, geometry);
        }),
        Msg::Resize(id, geometry) => guarded(slots, id, |slot| {
            resize_window(gpu, slot, geometry);
        }),
        Msg::Trim => trim_slots(gpu, slots),
        Msg::Detach(id, done) => {
            if let Some(slot) = slots.get_mut(&id) {
                slot.painted = None;
                slot.session.out_of_sight();
                let_go(gpu, slot);
                log::info!("surface {id}: detached after {} frames", slot.frames);
            }
            let _ = done.send(());
        }
        Msg::Input(id, input) => {
            if let Some(slot) = slots.get_mut(&id) {
                slot.session.input(input);
                slot.due = Some(Instant::now());
            }
        }
        Msg::Close(id) => {
            if slots.remove(&id).is_some() {
                log::info!("surface {id}: closed");
            }
        }
        Msg::Repaint(id, delay) => {
            if let Some(slot) = slots.get_mut(&id)
                && let Some(at) = Instant::now().checked_add(delay)
            {
                slot.due = Some(slot.due.map_or(at, |due| due.min(at)));
            }
        }
        Msg::Wake => {
            for slot in slots.values_mut() {
                if slot.painted.is_some() {
                    slot.due = Some(Instant::now());
                } else {
                    slot.session.check(slot.sink.as_mut());
                }
            }
        }
    }
}

fn attach_window(gpu: &mut Gpu, id: u64, slot: &mut Slot, window: NativeWindow, at: Geometry) {
    slot.geometry = at;
    slot.failures = 0;
    slot.not_before = None;
    match gpu.surface(window, at) {
        Ok(painted) => {
            log::info!(
                "surface {id}: attached {}x{} at {}",
                at.width,
                at.height,
                at.density
            );
            slot.painted = Some(painted);
            slot.due = Some(Instant::now());
        }
        Err(e) => {
            log::error!("surface {id}: cannot draw: {e}");
            slot.sink.failed();
        }
    }
}

/// A surface the driver refuses fails that surface, not the thread.
fn guarded(slots: &mut HashMap<u64, Slot>, id: u64, work: impl FnOnce(&mut Slot)) {
    let Some(slot) = slots.get_mut(&id) else {
        return;
    };
    if zalo_redact::catching(AssertUnwindSafe(|| work(slot))).is_err() {
        log::error!("surface {id}: the window was refused");
        slot.sink.failed();
        slots.remove(&id);
    }
}

fn resize_window(gpu: &Gpu, slot: &mut Slot, geometry: Geometry) {
    slot.geometry = geometry;
    slot.failures = 0;
    slot.not_before = None;
    if let (Some(painted), Some(state)) = (&mut slot.painted, &gpu.state) {
        painted.config.width = geometry.width;
        painted.config.height = geometry.height;
        painted.surface.configure(&state.device, &painted.config);
        slot.due = Some(Instant::now());
    }
}

fn trim_slots(gpu: &Gpu, slots: &mut HashMap<u64, Slot>) {
    for slot in slots.values_mut() {
        crate::media::trim(slot.session.ctx());
        // A detached one draws nothing that would let the textures go: an empty pass does.
        if recover::frees_by_hand(slot.painted.is_some(), slot.renderer.is_some()) {
            let ctx = slot.session.ctx().clone();
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
            apply(gpu, slot, &output.textures_delta);
            output.textures_delta.clear();
            let_go(gpu, slot);
        }
    }
}

/// A surface off the screen holds no emoji sheet, tens of megabytes of it: the next frame
/// loads it again. No pass is run, which would take the focus and close what is open.
fn let_go(gpu: &Gpu, slot: &mut Slot) {
    let ctx = slot.session.ctx().clone();
    crate::emoji_art::forget(&ctx);
    let mut delta = ctx.tex_manager().write().take_delta();
    apply(gpu, slot, &delta);
    delta.clear();
}

/// Takes the pictures a pass made and freed to the surface's renderer.
fn apply(gpu: &Gpu, slot: &mut Slot, textures: &egui::TexturesDelta) {
    if let (Some(state), Some(renderer)) = (&gpu.state, &mut slot.renderer) {
        upload(state, renderer, textures);
        for texture in &textures.free {
            renderer.free_texture(texture);
        }
        // Nothing may be drawn for a long time: the device lets the memory go when polled.
        if !textures.free.is_empty()
            && let Err(e) = state.device.poll(wgpu::PollType::Poll)
        {
            log::debug!("surface: the device was not polled: {e}");
        }
    }
}

fn upload(
    state: &egui_wgpu::RenderState,
    renderer: &mut egui_wgpu::Renderer,
    textures: &egui::TexturesDelta,
) {
    for (texture, deltas) in &textures.set {
        for delta in deltas {
            renderer.update_texture(&state.device, &state.queue, *texture, delta);
        }
    }
}

/// One frame. False: this surface cannot present.
fn draw(gpu: &Gpu, id: u64, slot: &mut Slot) -> bool {
    let (Some(state), Some(painted)) = (&gpu.state, &mut slot.painted) else {
        return true;
    };
    let renderer = slot.renderer.get_or_insert_with(|| {
        egui_wgpu::Renderer::new(
            &state.device,
            state.target_format,
            egui_wgpu::RendererOptions::default(),
        )
    });
    let limit = state.device.limits().max_texture_dimension_2d as usize;
    let output = slot.session.frame(slot.geometry, limit, slot.sink.as_mut());
    let ctx = slot.session.ctx().clone();
    upload(state, renderer, &output.textures_delta);
    let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
    let present = match painted.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
            let screen = egui_wgpu::ScreenDescriptor {
                size_in_pixels: [painted.config.width, painted.config.height],
                pixels_per_point: output.pixels_per_point,
            };
            paint(state, renderer, frame, &jobs, &screen, &ctx);
            if slot.frames == 0 {
                log::info!("surface {id}: first frame");
            }
            slot.frames += 1;
            slot.session.presented(slot.sink.as_mut());
            Present::Shown
        }
        // The next event draws.
        wgpu::CurrentSurfaceTexture::Occluded => Present::Away,
        wgpu::CurrentSurfaceTexture::Timeout => Present::Late,
        _ => Present::Failed,
    };
    let next = recover::after_present(&mut slot.failures, present);
    slot.not_before = None;
    if let Next::Retry(wait) = next {
        if present == Present::Failed {
            painted.surface.configure(&state.device, &painted.config);
        }
        slot.not_before = Some(Instant::now() + wait);
        slot.due = slot.not_before;
    }
    for texture in &output.textures_delta.free {
        renderer.free_texture(texture);
    }
    next != Next::GiveUp
}

fn paint(
    state: &egui_wgpu::RenderState,
    renderer: &mut egui_wgpu::Renderer,
    frame: wgpu::SurfaceTexture,
    jobs: &[egui::ClippedPrimitive],
    screen: &egui_wgpu::ScreenDescriptor,
    ctx: &egui::Context,
) {
    let mut encoder = state
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let extra = renderer.update_buffers(&state.device, &state.queue, &mut encoder, jobs, screen);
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
        renderer.render(&mut pass.forget_lifetime(), jobs, screen);
    }
    state
        .queue
        .submit(extra.into_iter().chain(std::iter::once(encoder.finish())));
    state.queue.present(frame);
}
