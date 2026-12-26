//! The old X11 system tray (`_NET_SYSTEM_TRAY`, `XEmbed`), for bars with no `StatusNotifierItem`
//! host: i3bar, Polybar, stalonetray, trayer. zalor asks the tray manager to adopt a small window,
//! draws the icon in it and, as the protocol has no menus, pops up its own ([`super::menu`]).
//!
//! All X work is on one thread with its own connection. [`super::linux`](super) allows the icon
//! only while there is no SNI host, so there are never two.
//!
//! <https://specifications.freedesktop.org/systemtray-spec/latest/>

use std::io::{Read as _, Write as _};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use x11rb::connection::Connection as _;
use x11rb::errors::{ReplyError, ReplyOrIdError};
use x11rb::protocol::Event;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, BackPixmap, ButtonPressEvent, ChangeGCAux, ChangeWindowAttributesAux,
    ClientMessageEvent, ColormapAlloc, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
    Gcontext, GrabMode, GrabStatus, ImageFormat, ImageOrder, PropMode, Rectangle, Visualid,
    Visualtype, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

use super::super::icon_with_count_from;
use super::menu::{self, Menu};
use super::text::Canvas;
use super::{TrayActions, TrayModel};

const REQUEST_DOCK: u32 = 0;
/// `_XEMBED_INFO`'s "map me" flag.
const XEMBED_MAPPED: u32 = 1;
/// The size before the tray gives the icon one.
const SIZE: u16 = 24;
/// The smallest icon that still carries the number of unread.
const COUNT_FROM: u32 = 14;
/// How long the start waits for a tray to take the icon in.
const DOCK_WAIT: Duration = Duration::from_secs(1);

const KEY_ESCAPE: u32 = 0xff1b;
const KEY_RETURN: u32 = 0xff0d;
const KEY_KP_ENTER: u32 = 0xff8d;
const KEY_UP: u32 = 0xff52;
const KEY_DOWN: u32 = 0xff54;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        MANAGER,
        _NET_SYSTEM_TRAY_OPCODE,
        _NET_SYSTEM_TRAY_VISUAL,
        _XEMBED_INFO,
        _NET_WM_NAME,
        UTF8_STRING,
    }
}

type Error = ReplyOrIdError;

enum Msg {
    /// Whether the icon may show: not while an SNI host shows one.
    Allowed(bool),
    Model(TrayModel),
    Shutdown,
}

/// The running tray thread.
pub(super) struct Handle {
    tx: Sender<Msg>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    fn send(&self, msg: Msg) {
        if self.tx.send(msg).is_ok() {
            // A full pipe already wakes the thread.
            let _ = (&self.wake).write(&[0]);
        }
    }

    pub(super) fn allow(&self, allowed: bool) {
        self.send(Msg::Allowed(allowed));
    }

    pub(super) fn update(&self, model: TrayModel) {
        self.send(Msg::Model(model));
    }

    /// Takes the icon out of the tray.
    pub(super) fn shutdown(&mut self) {
        self.send(Msg::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Connects to the X server `display` and follows its tray manager. `docked` hears whether the
/// icon is in a tray, the first time before this returns. `None` without an X server.
pub(super) fn start(
    display: &str,
    actions: TrayActions,
    allowed: bool,
    docked: impl Fn(bool) + Send + 'static,
) -> Option<Handle> {
    let (wake, woken) = UnixStream::pair().ok()?;
    wake.set_nonblocking(true).ok()?;
    woken.set_nonblocking(true).ok()?;
    let (tx, rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let display = display.to_owned();
    let thread = thread::Builder::new()
        .name("zalor-xembed".into())
        .spawn(move || {
            let mut state = match State::connect(&display, actions, Box::new(docked)) {
                Ok(state) => state,
                Err(e) => {
                    log::debug!("no XEmbed tray: {e}");
                    return;
                }
            };
            state.allowed = allowed;
            if let Err(e) = state.run(&rx, &woken, &ready_tx) {
                log::warn!("the XEmbed tray stopped: {e}");
            }
            state.report(false);
        })
        .map_err(|e| log::warn!("cannot start the XEmbed tray thread: {e}"))
        .ok()?;
    // An error means the thread could not connect (it dropped the sender).
    match ready_rx.recv_timeout(DOCK_WAIT * 3) {
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
        _ => Some(Handle {
            tx,
            wake,
            thread: Some(thread),
        }),
    }
}

/// The window the tray manager embeds.
struct Icon {
    window: Window,
    gc: Gcontext,
    visual: Visualtype,
    /// Has an alpha channel: the panel shows through where nothing is drawn.
    argb: bool,
    colormap: Option<u32>,
    size: (u16, u16),
}

struct OpenMenu {
    window: Window,
    gc: Gcontext,
    menu: Menu,
    hover: Option<usize>,
}

struct State {
    conn: RustConnection,
    screen: usize,
    root: Window,
    atoms: Atoms,
    selection: u32,
    actions: TrayActions,
    model: TrayModel,
    allowed: bool,
    manager: Option<Window>,
    icon: Option<Icon>,
    menu: Option<OpenMenu>,
    docked: Box<dyn Fn(bool) + Send>,
    reported: bool,
}

/// An 8-bit channel moved into the bits of `mask`.
fn channel(value: u8, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let bits = mask.count_ones().min(8);
    (u32::from(value) >> (8 - bits)) << mask.trailing_zeros()
}

/// The pixel of an opaque colour in a `TrueColor` visual.
fn pixel_value(visual: &Visualtype, argb: bool, [r, g, b]: [u8; 3]) -> u32 {
    let colors =
        channel(r, visual.red_mask) | channel(g, visual.green_mask) | channel(b, visual.blue_mask);
    if argb {
        colors | !(visual.red_mask | visual.green_mask | visual.blue_mask)
    } else {
        colors
    }
}

/// The dpi of `Xft.dpi` in the resource database, as a factor of 96.
fn scale_of(resources: &str) -> f32 {
    resources
        .lines()
        .find_map(|line| line.strip_prefix("Xft.dpi:"))
        .and_then(|v| v.trim().parse::<f32>().ok())
        .map_or(1.0, |dpi| (dpi / 96.0).clamp(1.0, 4.0))
}

/// Where a `size` menu opened at `at` goes on a monitor `(x, y, width, height)`: below and right
/// of the pointer, or above and left near an edge, never under the pointer itself.
fn place(at: (i32, i32), size: (i32, i32), monitor: (i32, i32, i32, i32)) -> (i32, i32) {
    let fit = |at: i32, size: i32, start: i32, length: i32| {
        if at + 1 + size <= start + length {
            at + 1
        } else {
            (at - 1 - size).max(start)
        }
    };
    (
        fit(at.0, size.0, monitor.0, monitor.2),
        fit(at.1, size.1, monitor.1, monitor.3),
    )
}

fn coordinate(value: i32) -> i16 {
    i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0)
}

impl State {
    fn connect(
        display: &str,
        actions: TrayActions,
        docked: Box<dyn Fn(bool) + Send>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (conn, screen) = RustConnection::connect(Some(display))?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        let selection = conn
            .intern_atom(false, format!("_NET_SYSTEM_TRAY_S{screen}").as_bytes())?
            .reply()?
            .atom;
        // MANAGER announcements go to the root window.
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        Ok(Self {
            conn,
            screen,
            root,
            atoms,
            selection,
            actions,
            model: TrayModel::default(),
            allowed: false,
            manager: None,
            icon: None,
            menu: None,
            docked,
            reported: false,
        })
    }

    fn report(&mut self, docked: bool) {
        if docked != self.reported {
            self.reported = docked;
            (self.docked)(docked);
        }
    }

    fn run(
        &mut self,
        rx: &Receiver<Msg>,
        woken: &UnixStream,
        ready: &SyncSender<()>,
    ) -> Result<(), Error> {
        self.find_manager()?;
        self.dock()?;
        let deadline = Instant::now() + DOCK_WAIT;
        while self.icon.is_some() && !self.reported && Instant::now() < deadline {
            self.handle_events()?;
            self.conn.flush()?;
            self.sleep(woken, Some(Duration::from_millis(20)));
        }
        let _ = ready.send(());
        loop {
            loop {
                match rx.try_recv() {
                    Ok(Msg::Model(model)) => self.set_model(model)?,
                    Ok(Msg::Allowed(allowed)) => self.set_allowed(allowed)?,
                    Ok(Msg::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                        self.undock()?;
                        self.conn.sync()?;
                        return Ok(());
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            // Last before sleeping: replies read above may have queued events.
            self.handle_events()?;
            self.conn.flush()?;
            self.sleep(woken, None);
        }
    }

    /// Waits for the server, a message or the timeout.
    fn sleep(&self, woken: &UnixStream, timeout: Option<Duration>) {
        let timeout = timeout.and_then(|t| Timespec::try_from(t).ok());
        let server = self.conn.stream().as_fd();
        let mut fds = [
            PollFd::from_borrowed_fd(server, PollFlags::IN),
            PollFd::from_borrowed_fd(woken.as_fd(), PollFlags::IN),
        ];
        if let Err(e) = poll(&mut fds, timeout.as_ref())
            && e != rustix::io::Errno::INTR
        {
            log::debug!("cannot wait for the X server: {e}");
            thread::sleep(Duration::from_millis(100));
        }
        let mut sink = [0; 64];
        while matches!((&mut &*woken).read(&mut sink), Ok(n) if n > 0) {}
    }

    fn handle_events(&mut self) -> Result<(), Error> {
        while let Some(event) = self.conn.poll_for_event()? {
            self.handle(event)?;
        }
        Ok(())
    }

    fn set_model(&mut self, model: TrayModel) -> Result<(), Error> {
        let looks = |m: &TrayModel| (m.badge(), m.busy_dot());
        let redraw = looks(&model) != looks(&self.model);
        self.model = model;
        if redraw {
            self.draw_icon()?;
        }
        Ok(())
    }

    fn set_allowed(&mut self, allowed: bool) -> Result<(), Error> {
        self.allowed = allowed;
        if allowed {
            self.find_manager()?;
            self.dock()
        } else {
            self.undock()
        }
    }

    /// Looks up the tray manager and watches its window, to see it go.
    fn find_manager(&mut self) -> Result<(), Error> {
        let owner = self
            .conn
            .get_selection_owner(self.selection)?
            .reply()?
            .owner;
        let owner = if owner == NONE {
            None
        } else {
            let watched = self
                .conn
                .change_window_attributes(
                    owner,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
                )?
                .check();
            match watched {
                Ok(()) => Some(owner),
                // Gone between the two calls.
                Err(ReplyError::X11Error(_)) => None,
                Err(e) => return Err(e.into()),
            }
        };
        if owner != self.manager {
            self.undock()?;
            self.manager = owner;
        }
        Ok(())
    }

    /// A visual of the screen and its depth.
    fn find_visual(&self, id: Visualid) -> Option<(u8, Visualtype)> {
        let depths = &self.conn.setup().roots[self.screen].allowed_depths;
        depths.iter().find_map(|d| {
            d.visuals
                .iter()
                .find(|v| v.visual_id == id)
                .map(|v| (d.depth, *v))
        })
    }

    /// The visual the manager asks icons to use, or the screen's own.
    fn icon_visual(&self, manager: Window) -> Result<Option<(u8, Visualtype)>, Error> {
        let asked: Option<Visualid> = self
            .conn
            .get_property(
                false,
                manager,
                self.atoms._NET_SYSTEM_TRAY_VISUAL,
                AtomEnum::VISUALID,
                0,
                1,
            )?
            .reply()
            .ok()
            .and_then(|r| r.value32()?.next());
        let root_visual = self.conn.setup().roots[self.screen].root_visual;
        Ok(asked
            .and_then(|id| self.find_visual(id))
            .or_else(|| self.find_visual(root_visual)))
    }

    fn dock(&mut self) -> Result<(), Error> {
        let Some(manager) = self.manager else {
            return Ok(());
        };
        if !self.allowed || self.icon.is_some() {
            return Ok(());
        }
        let Some((depth, visual)) = self.icon_visual(manager)? else {
            return Ok(());
        };
        let root_visual = self.conn.setup().roots[self.screen].root_visual;
        let argb = depth == 32;
        let mut aux = CreateWindowAux::new().border_pixel(0).event_mask(
            EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::BUTTON_PRESS,
        );
        aux = if argb {
            aux.background_pixel(0)
        } else {
            // The panel's own background shows round the icon.
            aux.background_pixmap(u32::from(BackPixmap::PARENT_RELATIVE))
        };
        let colormap = if visual.visual_id == root_visual {
            None
        } else {
            let colormap = self.conn.generate_id()?;
            self.conn.create_colormap(
                ColormapAlloc::NONE,
                colormap,
                self.root,
                visual.visual_id,
            )?;
            aux = aux.colormap(colormap);
            Some(colormap)
        };
        let window = self.conn.generate_id()?;
        let depth = if colormap.is_some() {
            depth
        } else {
            COPY_DEPTH_FROM_PARENT
        };
        self.conn.create_window(
            depth,
            window,
            self.root,
            0,
            0,
            SIZE,
            SIZE,
            0,
            WindowClass::INPUT_OUTPUT,
            visual.visual_id,
            &aux,
        )?;
        let gc = self.conn.generate_id()?;
        self.conn.create_gc(gc, window, &CreateGCAux::new())?;
        self.conn.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms._XEMBED_INFO,
            self.atoms._XEMBED_INFO,
            &[0, XEMBED_MAPPED],
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"zalor\0zalor\0",
        )?;
        for (name, kind) in [
            (u32::from(AtomEnum::WM_NAME), u32::from(AtomEnum::STRING)),
            (self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING),
        ] {
            self.conn
                .change_property8(PropMode::REPLACE, window, name, kind, b"zalor")?;
        }
        self.icon = Some(Icon {
            window,
            gc,
            visual,
            argb,
            colormap,
            size: (SIZE, SIZE),
        });
        let request = ClientMessageEvent::new(
            32,
            manager,
            self.atoms._NET_SYSTEM_TRAY_OPCODE,
            [CURRENT_TIME, REQUEST_DOCK, window, 0, 0],
        );
        self.conn
            .send_event(false, manager, EventMask::NO_EVENT, request)?;
        Ok(())
    }

    fn undock(&mut self) -> Result<(), Error> {
        self.close_menu()?;
        if let Some(icon) = self.icon.take() {
            // Any of these may be gone with the manager; those errors come back as events.
            self.conn.free_gc(icon.gc)?;
            self.conn.destroy_window(icon.window)?;
            if let Some(colormap) = icon.colormap {
                self.conn.free_colormap(colormap)?;
            }
        }
        self.report(false);
        Ok(())
    }

    #[expect(clippy::many_single_char_names, reason = "x, y and a pixel")]
    fn draw_icon(&mut self) -> Result<(), Error> {
        let Some(icon) = &self.icon else {
            return Ok(());
        };
        let (width, height) = icon.size;
        let side = width.min(height);
        if side == 0 {
            return Ok(());
        }
        let (left, top) = ((width - side) / 2, (height - side) / 2);
        let (badge, dot) = (self.model.badge(), self.model.busy_dot());
        let rgba = icon_with_count_from(COUNT_FROM, u32::from(side), badge, dot);
        // Runs of one colour as rectangles: no image formats or byte orders to care about.
        let mut runs: Vec<([u8; 3], Vec<Rectangle>)> = Vec::new();
        for (y, row) in (0..side).zip(rgba.chunks_exact(usize::from(side) * 4)) {
            let mut x = 0;
            let pixels = row.as_chunks::<4>().0;
            for run in pixels.chunk_by(|a, b| a == b) {
                let length = u16::try_from(run.len()).unwrap_or(side);
                let [r, g, b, a] = run[0];
                if a != 0 {
                    let color = [r, g, b];
                    let rectangle = Rectangle {
                        x: coordinate(i32::from(left + x)),
                        y: coordinate(i32::from(top + y)),
                        width: length,
                        height: 1,
                    };
                    match runs.iter_mut().find(|(c, _)| *c == color) {
                        Some((_, all)) => all.push(rectangle),
                        None => runs.push((color, vec![rectangle])),
                    }
                }
                x += length;
            }
        }
        self.conn.clear_area(false, icon.window, 0, 0, 0, 0)?;
        for (color, rectangles) in runs {
            let pixel = pixel_value(&icon.visual, icon.argb, color);
            self.conn
                .change_gc(icon.gc, &ChangeGCAux::new().foreground(pixel))?;
            self.conn
                .poly_fill_rectangle(icon.window, icon.gc, &rectangles)?;
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Result<(), Error> {
        let icon = self.icon.as_ref().map(|i| i.window);
        let menu = self.menu.as_ref().map(|m| m.window);
        match event {
            Event::ClientMessage(e)
                if e.window == self.root
                    && e.type_ == self.atoms.MANAGER
                    && e.data.as_data32()[1] == self.selection =>
            {
                self.find_manager()?;
                self.dock()?;
            }
            Event::DestroyNotify(e) if Some(e.window) == self.manager => {
                self.undock()?;
                self.manager = None;
                // Another tray may have taken over before this one went.
                self.find_manager()?;
                self.dock()?;
            }
            // The tray let go of the icon (or died): a new one announces itself.
            Event::DestroyNotify(e) if Some(e.window) == icon => self.undock()?,
            Event::ReparentNotify(e) if Some(e.window) == icon => {
                if e.parent == self.root {
                    self.undock()?;
                } else {
                    self.report(true);
                }
            }
            Event::ConfigureNotify(e) if Some(e.window) == icon => {
                if let Some(icon) = &mut self.icon
                    && icon.size != (e.width, e.height)
                {
                    icon.size = (e.width, e.height);
                    self.draw_icon()?;
                }
            }
            Event::Expose(e) if Some(e.window) == icon && e.count == 0 => self.draw_icon()?,
            Event::Expose(e) if Some(e.window) == menu && e.count == 0 => self.draw_menu()?,
            Event::ButtonPress(e) if Some(e.event) == icon => match e.detail {
                1 => {
                    self.close_menu()?;
                    self.actions.run(super::TrayAction::ToggleVisible);
                }
                3 => self.open_menu(&e)?,
                _ => {}
            },
            Event::ButtonPress(e) if Some(e.event) == menu => {
                if self.outside_menu(e.event_x, e.event_y) {
                    self.close_menu()?;
                }
            }
            Event::MotionNotify(e) if Some(e.event) == menu => {
                let at = self
                    .menu
                    .as_ref()
                    .and_then(|m| m.menu.hit(e.event_x, e.event_y));
                self.hover(at)?;
            }
            // The menu opens beside the pointer, so the release of the opening click is outside.
            Event::ButtonRelease(e) if Some(e.event) == menu && matches!(e.detail, 1 | 3) => {
                let at = self
                    .menu
                    .as_ref()
                    .and_then(|m| m.menu.hit(e.event_x, e.event_y));
                if let Some(index) = at {
                    self.pick(index)?;
                }
            }
            Event::KeyPress(e) if Some(e.event) == menu => self.key(e.detail)?,
            Event::Error(e) => log::debug!("X error in the tray: {e:?}"),
            _ => {}
        }
        Ok(())
    }

    fn outside_menu(&self, x: i16, y: i16) -> bool {
        self.menu.as_ref().is_some_and(|m| {
            let inside = |at: i16, size: u16| u16::try_from(at).is_ok_and(|a| a < size);
            !(inside(x, m.menu.width) && inside(y, m.menu.height))
        })
    }

    fn key(&mut self, code: u8) -> Result<(), Error> {
        let keysym = self
            .conn
            .get_keyboard_mapping(code, 1)?
            .reply()?
            .keysyms
            .first()
            .copied()
            .unwrap_or(0);
        let Some(open) = &self.menu else {
            return Ok(());
        };
        match keysym {
            KEY_ESCAPE => self.close_menu()?,
            KEY_UP | KEY_DOWN => {
                let next = open.menu.step(open.hover, keysym == KEY_DOWN);
                self.hover(next)?;
            }
            KEY_RETURN | KEY_KP_ENTER => {
                if let Some(index) = open.hover {
                    self.pick(index)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn hover(&mut self, at: Option<usize>) -> Result<(), Error> {
        if let Some(open) = &mut self.menu
            && open.hover != at
        {
            open.hover = at;
            self.draw_menu()?;
        }
        Ok(())
    }

    fn pick(&mut self, index: usize) -> Result<(), Error> {
        let action = self
            .menu
            .as_ref()
            .and_then(|m| m.menu.action(index).cloned());
        self.close_menu()?;
        if let Some(action) = action {
            self.actions.run(action);
        }
        Ok(())
    }

    /// The monitor at `(x, y)`, or the whole screen.
    fn monitor_at(&self, x: i32, y: i32) -> (i32, i32, i32, i32) {
        let screen = &self.conn.setup().roots[self.screen];
        let whole = (
            0,
            0,
            i32::from(screen.width_in_pixels),
            i32::from(screen.height_in_pixels),
        );
        self.conn
            .randr_get_monitors(self.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| {
                r.monitors
                    .iter()
                    .map(|m| {
                        (
                            i32::from(m.x),
                            i32::from(m.y),
                            i32::from(m.width),
                            i32::from(m.height),
                        )
                    })
                    .find(|&(mx, my, w, h)| x >= mx && x < mx + w && y >= my && y < my + h)
            })
            .unwrap_or(whole)
    }

    fn open_menu(&mut self, press: &ButtonPressEvent) -> Result<(), Error> {
        self.close_menu()?;
        let resources = self
            .conn
            .get_property(
                false,
                self.root,
                AtomEnum::RESOURCE_MANAGER,
                AtomEnum::STRING,
                0,
                1 << 16,
            )?
            .reply()?
            .value;
        let settings = self.actions.settings.get();
        let now = crate::notify::Clock::now().now_ms;
        let menu = Menu::new(
            menu::entries(&self.model, settings.dnd_until_ms, now),
            scale_of(&String::from_utf8_lossy(&resources)),
        );
        let at = (i32::from(press.root_x), i32::from(press.root_y));
        let (x, y) = place(
            at,
            (i32::from(menu.width), i32::from(menu.height)),
            self.monitor_at(at.0, at.1),
        );
        let window = self.conn.generate_id()?;
        let aux = CreateWindowAux::new().override_redirect(1).event_mask(
            EventMask::EXPOSURE
                | EventMask::KEY_PRESS
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION,
        );
        let screen = &self.conn.setup().roots[self.screen];
        self.conn.create_window(
            screen.root_depth,
            window,
            self.root,
            coordinate(x),
            coordinate(y),
            menu.width,
            menu.height,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &aux,
        )?;
        let gc = self.conn.generate_id()?;
        self.conn.create_gc(gc, window, &CreateGCAux::new())?;
        self.conn.map_window(window)?;
        self.menu = Some(OpenMenu {
            window,
            gc,
            menu,
            hover: None,
        });
        // Without the pointer a click elsewhere could not close the menu.
        let mut grabbed = false;
        for _ in 0..10 {
            let status = self
                .conn
                .grab_pointer(
                    false,
                    window,
                    EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    CURRENT_TIME,
                )?
                .reply()?
                .status;
            grabbed = status == GrabStatus::SUCCESS;
            if grabbed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !grabbed {
            log::debug!("cannot grab the pointer for the tray menu");
            return self.close_menu();
        }
        // For Escape and the arrows; the menu works without.
        self.conn
            .grab_keyboard(
                false,
                window,
                CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .reply()?;
        Ok(())
    }

    fn close_menu(&mut self) -> Result<(), Error> {
        if let Some(open) = self.menu.take() {
            self.conn.ungrab_pointer(CURRENT_TIME)?;
            self.conn.ungrab_keyboard(CURRENT_TIME)?;
            self.conn.free_gc(open.gc)?;
            self.conn.destroy_window(open.window)?;
        }
        Ok(())
    }

    fn draw_menu(&self) -> Result<(), Error> {
        let Some(open) = &self.menu else {
            return Ok(());
        };
        let canvas = open.menu.paint(open.hover);
        self.put(open.window, open.gc, &canvas)
    }

    /// Sends a picture to a window of the screen's own visual.
    fn put(&self, window: Window, gc: Gcontext, canvas: &Canvas) -> Result<(), Error> {
        let setup = self.conn.setup();
        let screen = &setup.roots[self.screen];
        let depth = screen.root_depth;
        let Some((_, visual)) = self.find_visual(screen.root_visual) else {
            return Ok(());
        };
        let Some(format) = setup.pixmap_formats.iter().find(|f| f.depth == depth) else {
            return Ok(());
        };
        let bytes = usize::from(format.bits_per_pixel / 8);
        let pad = usize::from(format.scanline_pad / 8).max(1);
        let line = (usize::from(canvas.width) * bytes).div_ceil(pad) * pad;
        let mut data = vec![0; line * usize::from(canvas.height)];
        for (row, pixels) in data
            .chunks_exact_mut(line)
            .zip(canvas.pixels.chunks_exact(usize::from(canvas.width)))
        {
            for (out, color) in row.chunks_exact_mut(bytes).zip(pixels) {
                let [_, r, g, b] = color.to_be_bytes();
                let value = pixel_value(&visual, false, [r, g, b]);
                if setup.image_byte_order == ImageOrder::MSB_FIRST {
                    out.copy_from_slice(&value.to_be_bytes()[4 - bytes.min(4)..]);
                } else {
                    out.copy_from_slice(&value.to_le_bytes()[..bytes.min(4)]);
                }
            }
        }
        self.conn.put_image(
            ImageFormat::Z_PIXMAP,
            window,
            gc,
            canvas.width,
            canvas.height,
            0,
            0,
            0,
            depth,
            &data,
        )?;
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn the_menu_opens_on_screen_and_beside_the_pointer() {
        let monitor = (1920, 0, 1920, 1080);
        assert_eq!(place((2000, 5), (200, 300), monitor), (2001, 6));
        // A bar at the bottom, the icon at the right end.
        assert_eq!(place((3830, 1070), (200, 300), monitor), (3629, 769));
        // Never left of or above the monitor.
        assert_eq!(place((1930, 1070), (3000, 2000), monitor), (1920, 0));
    }

    #[test]
    fn colors_fit_the_visual() {
        let visual = |red_mask, green_mask, blue_mask| Visualtype {
            red_mask,
            green_mask,
            blue_mask,
            ..Visualtype::default()
        };
        let rgb = visual(0xff_0000, 0xff00, 0xff);
        assert_eq!(pixel_value(&rgb, false, [1, 2, 3]), 0x0001_0203);
        assert_eq!(pixel_value(&rgb, true, [1, 2, 3]), 0xff01_0203);
        let high = visual(0xf800, 0x07e0, 0x001f);
        assert_eq!(pixel_value(&high, false, [255, 255, 255]), 0xffff);
        assert_eq!(pixel_value(&high, false, [255, 0, 0]), 0xf800);
    }

    #[test]
    fn the_scale_follows_xft_dpi() {
        assert!((scale_of("Xft.dpi:\t192\nXft.hinting:\t1\n") - 2.0).abs() < f32::EPSILON);
        assert!((scale_of("") - 1.0).abs() < f32::EPSILON);
    }

    /// A stand-in tray manager: owns the selection and embeds whatever asks to dock.
    pub(in super::super) struct Manager {
        conn: RustConnection,
        window: Window,
        opcode: u32,
    }

    impl Manager {
        pub(in super::super) fn new(display: &str) -> Self {
            let (conn, screen) = RustConnection::connect(Some(display)).unwrap();
            let root = conn.setup().roots[screen].root;
            let atom = |name: &str| {
                conn.intern_atom(false, name.as_bytes())
                    .unwrap()
                    .reply()
                    .unwrap()
                    .atom
            };
            let selection = atom(&format!("_NET_SYSTEM_TRAY_S{screen}"));
            let (opcode, manager) = (atom("_NET_SYSTEM_TRAY_OPCODE"), atom("MANAGER"));
            let window = conn.generate_id().unwrap();
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                100,
                32,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(0x0011_2233),
            )
            .unwrap();
            conn.map_window(window).unwrap();
            conn.set_selection_owner(window, selection, CURRENT_TIME)
                .unwrap();
            let announce =
                ClientMessageEvent::new(32, root, manager, [CURRENT_TIME, selection, window, 0, 0]);
            conn.send_event(false, root, EventMask::STRUCTURE_NOTIFY, announce)
                .unwrap();
            conn.sync().unwrap();
            Self {
                conn,
                window,
                opcode,
            }
        }

        /// Embeds the next icon that asks and returns its window.
        pub(in super::super) fn embed(&self) -> Window {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                assert!(Instant::now() < deadline, "no dock request");
                match self.conn.poll_for_event().unwrap() {
                    Some(Event::ClientMessage(e)) if e.type_ == self.opcode => {
                        let icon = e.data.as_data32()[2];
                        self.conn.reparent_window(icon, self.window, 4, 0).unwrap();
                        self.conn
                            .configure_window(
                                icon,
                                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                                    .width(32)
                                    .height(32),
                            )
                            .unwrap();
                        self.conn.map_window(icon).unwrap();
                        self.conn.sync().unwrap();
                        return icon;
                    }
                    Some(_) => {}
                    None => thread::sleep(Duration::from_millis(10)),
                }
            }
        }

        /// How many icons are embedded.
        pub(in super::super) fn icons(&self) -> usize {
            self.conn
                .query_tree(self.window)
                .unwrap()
                .reply()
                .unwrap()
                .children
                .len()
        }

        fn shows_now(&self, icon: Window, color: u32) -> bool {
            self.conn
                .get_image(ImageFormat::Z_PIXMAP, icon, 0, 0, 32, 32, !0)
                .unwrap()
                .reply()
                .is_ok_and(|image| {
                    image
                        .data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| u32::from_le_bytes(*p) & 0x00ff_ffff == color)
                })
        }

        /// Whether any pixel of the icon is `color`, once it has had time to draw.
        fn shows(&self, icon: Window, color: u32) -> bool {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if self.shows_now(icon, color) {
                    return true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        }

        fn click(&self, icon: Window, button: u8) {
            let press = ButtonPressEvent {
                response_type: x11rb::protocol::xproto::BUTTON_PRESS_EVENT,
                detail: button,
                event: icon,
                root_x: 10,
                root_y: 10,
                same_screen: true,
                ..ButtonPressEvent::default()
            };
            self.conn
                .send_event(false, icon, EventMask::BUTTON_PRESS, press)
                .unwrap();
            self.conn.sync().unwrap();
        }
    }

    /// Run under a private X server with nothing in its tray, e.g.
    /// `xvfb-run sh -c 'ZALOR_TEST_X11_DISPLAY=$DISPLAY cargo test -p zalor xembed -- --ignored'`.
    #[test]
    #[ignore = "needs a private X server: ZALOR_TEST_X11_DISPLAY"]
    fn the_icon_follows_the_tray_manager() {
        use zalor_ui::ShellRequest;

        let display = std::env::var("ZALOR_TEST_X11_DISPLAY").expect("a private X server");
        let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        let actions = TrayActions {
            shell,
            settings: crate::settings::SharedSettings::new(
                crate::settings::Settings::default(),
                None,
            ),
        };
        let (docked_tx, docked) = mpsc::channel();
        let next = || docked.recv_timeout(Duration::from_secs(10));
        let mut tray = start(&display, actions, true, move |d| {
            let _ = docked_tx.send(d);
        })
        .expect("an X server");
        assert!(docked.try_recv().is_err(), "no tray yet");

        let manager = Manager::new(&display);
        let icon = manager.embed();
        assert_eq!(next(), Ok(true));
        assert!(manager.shows(icon, 0x0000_68ff), "the blue icon");
        assert!(!manager.shows_now(icon, 0x00e5_3935));
        tray.update(TrayModel {
            signed_in: true,
            unread: 3,
            ..TrayModel::default()
        });
        assert!(manager.shows(icon, 0x00e5_3935), "the red badge");

        manager.click(icon, 1);
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(10)),
            Ok(ShellRequest::ToggleVisible)
        );

        // An SNI host comes and goes.
        tray.allow(false);
        assert_eq!(next(), Ok(false));
        tray.allow(true);
        let icon = manager.embed();
        assert_eq!(next(), Ok(true));
        assert!(manager.shows(icon, 0x00e5_3935), "the badge stays");

        // The panel restarts.
        drop(manager);
        assert_eq!(next(), Ok(false));
        let manager = Manager::new(&display);
        manager.embed();
        assert_eq!(next(), Ok(true));

        tray.shutdown();
        assert_eq!(next(), Ok(false));
    }
}
