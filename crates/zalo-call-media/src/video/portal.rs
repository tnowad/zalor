//! The camera through the desktop's camera portal and `PipeWire`, for where `/dev/video*` cannot be
//! opened (the Flatpak). Never tried with a real camera.
//!
//! The portal is asked when a capture starts, that is when the camera is switched on, and at no
//! other time. Dropping the capture lets the camera go.

use std::cell::{Cell, RefCell};
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use pipewire as pw;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::format_utils::parse_format;
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::{self, Pod, serialize::PodSerializer};
use pw::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};

use super::frame::I420Frame;
use super::raw::{self, MAX_SIDE, RawFormat};

/// Why there is no picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The user, or the system's settings, said no.
    Refused,
    Failed(String),
}

/// Who gives the way to the cameras.
pub trait Access: Send + 'static {
    /// Asks, and returns the `PipeWire` connection that shows the cameras.
    fn open(self) -> Result<OwnedFd, Trouble>;
}

/// The desktop's `org.freedesktop.portal.Camera`.
#[derive(Debug)]
pub struct DesktopPortal;

impl Access for DesktopPortal {
    fn open(self) -> Result<OwnedFd, Trouble> {
        use ashpd::desktop::ResponseError;
        use ashpd::desktop::camera::{Camera, CameraAccessOptions, OpenPipeWireRemoteOptions};

        let trouble = |e: ashpd::Error| match e {
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(ashpd::PortalError::NotAllowed(_)) => Trouble::Refused,
            e => Trouble::Failed(format!("the camera portal: {e}")),
        };
        pollster::block_on(async {
            let camera = Camera::new().await.map_err(trouble)?;
            let request = camera.request_access(CameraAccessOptions::default()).await;
            request.and_then(|r| r.response()).map_err(trouble)?;
            camera
                .open_pipe_wire_remote(OpenPipeWireRemoteOptions::default())
                .await
                .map_err(trouble)
        })
    }
}

/// The cameras seen the last time one was opened: listing them needs the access that only
/// switching the camera on asks for.
static KNOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn known_cameras() -> Vec<String> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// A running capture; dropping it lets the camera go.
pub struct PortalCapture {
    stop: Arc<AtomicBool>,
    /// The portal has answered: the thread ends at once when told to.
    answered: Arc<AtomicBool>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for PortalCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PortalCapture").finish_non_exhaustive()
    }
}

impl Drop for PortalCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.quit.send(());
        // While the system's question is still open the thread waits for it: not waited for
        // here, it opens nothing afterwards.
        if self.answered.load(Ordering::SeqCst)
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

impl PortalCapture {
    /// Starts capturing from the camera called `wanted`, or the first one.
    pub fn start(
        access: impl Access,
        wanted: Option<String>,
        on_frame: impl FnMut(I420Frame) + Send + 'static,
        on_trouble: impl Fn(Trouble) + Send + 'static,
    ) -> Result<Self, Trouble> {
        let stop = Arc::new(AtomicBool::new(false));
        let answered = Arc::new(AtomicBool::new(false));
        let (quit, quitting) = pw::channel::channel();
        let (flag, told) = (stop.clone(), answered.clone());
        let thread = std::thread::Builder::new()
            .name("zalor-portal-camera".into())
            .spawn(move || {
                let fd = access.open();
                told.store(true, Ordering::SeqCst);
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                let on_trouble: Rc<dyn Fn(Trouble)> = Rc::new(on_trouble);
                let ran = fd.and_then(|fd| {
                    let trouble = on_trouble.clone();
                    let frames = Box::new(on_frame);
                    capture(fd, wanted.as_deref(), quitting, &flag, frames, trouble)
                        .map_err(|e| Trouble::Failed(format!("PipeWire: {e}")))
                });
                if let Err(trouble) = ran
                    && !flag.load(Ordering::SeqCst)
                {
                    on_trouble(trouble);
                }
            })
            .map_err(|e| Trouble::Failed(e.to_string()))?;
        Ok(Self {
            stop,
            answered,
            quit,
            thread: Some(thread),
        })
    }
}

/// What the stream settled on.
#[derive(Default)]
struct Negotiated {
    format: Option<RawFormat>,
    width: u32,
    height: u32,
    bad: u32,
}

fn capture(
    fd: OwnedFd,
    wanted: Option<&str>,
    quitting: pw::channel::Receiver<()>,
    stop: &Arc<AtomicBool>,
    on_frame: Box<dyn FnMut(I420Frame)>,
    on_trouble: Rc<dyn Fn(Trouble)>,
) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(fd, None)?;
    let quit = mainloop.clone();
    let _quitting = quitting.attach(mainloop.loop_(), move |()| quit.quit());

    let cameras = list(&mainloop, &core, &on_trouble)?;
    let Some(cameras) = cameras else {
        return Ok(());
    };
    if stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) =
        cameras.iter().map(|(_, name)| name.clone()).collect();
    let chosen = cameras
        .iter()
        .find(|(_, name)| wanted == Some(name.as_str()))
        .or_else(|| cameras.first());
    let Some(&(node, _)) = chosen else {
        on_trouble(Trouble::Failed("no camera".to_owned()));
        return Ok(());
    };

    stream(&mainloop, &core, node, stop, on_frame, on_trouble)
}

/// The cameras as (node, name); `None` when the connection ended first.
fn list(
    mainloop: &pw::main_loop::MainLoopRc,
    core: &pw::core::CoreRc,
    on_trouble: &Rc<dyn Fn(Trouble)>,
) -> Result<Option<Vec<(u32, String)>>, pw::Error> {
    // The cameras, as (node, name): all of them are there once `sync` is answered.
    let found: Rc<RefCell<Vec<(u32, String)>>> = Rc::default();
    let seen = found.clone();
    let registry = core.get_registry_rc()?;
    let _registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            if let Some(props) = &global.props
                && props.get("media.class") == Some("Video/Source")
            {
                let name = props
                    .get("node.description")
                    .or_else(|| props.get("node.name"))
                    .unwrap_or("Camera");
                seen.borrow_mut().push((global.id, name.to_owned()));
            }
        })
        .register();
    let pending = core.sync(0)?;
    let (done, broken) = (mainloop.clone(), mainloop.clone());
    let trouble = on_trouble.clone();
    let listed = Rc::new(Cell::new(false));
    let complete = listed.clone();
    let _core_listener = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE && seq == pending {
                complete.set(true);
                done.quit();
            }
        })
        .error(move |id, _, _, message| {
            if id == pw::core::PW_ID_CORE {
                trouble(Trouble::Failed(format!("PipeWire: {message}")));
                broken.quit();
            }
        })
        .register();
    mainloop.run();
    Ok(listed.get().then(|| found.take()))
}

/// Takes the pictures of `node` until told to stop.
fn stream(
    mainloop: &pw::main_loop::MainLoopRc,
    core: &pw::core::CoreRc,
    node: u32,
    stop: &Arc<AtomicBool>,
    mut on_frame: Box<dyn FnMut(I420Frame)>,
    on_trouble: Rc<dyn Fn(Trouble)>,
) -> Result<(), pw::Error> {
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "zalor camera",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Camera",
        },
    )?;
    // PipeWire going away mid-call is said, not left as a frozen picture.
    let (gone, lost) = (mainloop.clone(), on_trouble.clone());
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, _, message| {
            if id == pw::core::PW_ID_CORE {
                lost(Trouble::Failed(format!("PipeWire: {message}")));
                gone.quit();
            }
        })
        .register();
    let stopped = stop.clone();
    let (ended, unreadable) = (mainloop.clone(), on_trouble.clone());
    let failed = on_trouble;
    let _stream_listener = stream
        .add_local_listener_with_user_data(Negotiated::default())
        .state_changed(move |_, _, _, state| {
            if let pw::stream::StreamState::Error(e) = state {
                failed(Trouble::Failed(format!("PipeWire: {e}")));
                ended.quit();
            }
        })
        .param_changed(|_, got, id, param| {
            let Some(param) = param else { return };
            if id != ParamType::Format.as_raw() {
                return;
            }
            got.format = None;
            let Ok((MediaType::Video, subtype)) = parse_format(param) else {
                return;
            };
            if subtype == MediaSubtype::Mjpg {
                got.format = Some(RawFormat::Mjpeg);
                return;
            }
            let mut info = VideoInfoRaw::default();
            if subtype != MediaSubtype::Raw || info.parse(param).is_err() {
                return;
            }
            got.format = match info.format() {
                VideoFormat::YUY2 => Some(RawFormat::Yuy2),
                VideoFormat::NV12 => Some(RawFormat::Nv12),
                _ => None,
            };
            (got.width, got.height) = (info.size().width, info.size().height);
        })
        .process(move |stream, got| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(format) = got.format else { return };
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Some((first, rest)) = buffer.datas_mut().split_first_mut() else {
                return;
            };
            let chunk = first.chunk();
            let (offset, size, stride) = (chunk.offset(), chunk.size(), chunk.stride());
            let second = rest.first_mut().and_then(|d| {
                let (offset, size) = (d.chunk().offset(), d.chunk().size());
                d.data().and_then(|all| part(all, offset, size))
            });
            let picture = first
                .data()
                .and_then(|all| part(all, offset, size))
                .and_then(|data| {
                    let second = second.as_deref();
                    raw::convert(format, got.width, got.height, stride, data, second)
                });
            if let Some(picture) = picture {
                got.bad = 0;
                on_frame(picture);
            } else {
                got.bad = got.bad.saturating_add(1);
                if got.bad == 30 {
                    unreadable(Trouble::Failed("cannot read the camera's pictures".into()));
                }
            }
        })
        .register()?;

    let formats = formats().ok_or(pw::Error::CreationFailed)?;
    let mut params: Vec<&Pod> = formats.iter().filter_map(|b| Pod::from_bytes(b)).collect();
    stream.connect(
        Direction::Input,
        Some(node),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// The bytes a chunk names, if they are there.
fn part(all: &mut [u8], offset: u32, size: u32) -> Option<&mut [u8]> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(usize::try_from(size).ok()?)?;
    all.get_mut(start..end)
}

/// What is asked for: raw YUY2 or NV12, else MJPEG, near 640x480 at 30 pictures a second.
fn formats() -> Option<[Vec<u8>; 2]> {
    let size = || {
        pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 640,
                height: 480
            },
            Rectangle {
                width: 2,
                height: 2
            },
            Rectangle {
                width: MAX_SIDE,
                height: MAX_SIDE
            }
        )
    };
    let rate = || {
        pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 30, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 120, denom: 1 }
        )
    };
    let raw = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::YUY2,
            VideoFormat::YUY2,
            VideoFormat::NV12
        ),
        size(),
        rate(),
    );
    let mjpeg = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Mjpg),
        size(),
        rate(),
    );
    let bytes = |object| {
        PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(object))
            .ok()
            .map(|(cursor, _)| cursor.into_inner())
    };
    Some([bytes(raw)?, bytes(mjpeg)?])
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// A made-up portal: answers when told to, with what it was given.
    struct MadeUp(mpsc::Receiver<Result<OwnedFd, Trouble>>);

    impl Access for MadeUp {
        fn open(self) -> Result<OwnedFd, Trouble> {
            self.0.recv().unwrap_or(Err(Trouble::Refused))
        }
    }

    fn start(
        answer: mpsc::Receiver<Result<OwnedFd, Trouble>>,
    ) -> (PortalCapture, mpsc::Receiver<Trouble>) {
        let (tx, troubles) = mpsc::channel();
        let capture = PortalCapture::start(
            MadeUp(answer),
            None,
            |_| panic!("no camera, no picture"),
            move |trouble| {
                let _ = tx.send(trouble);
            },
        )
        .unwrap();
        (capture, troubles)
    }

    const SOON: Duration = Duration::from_secs(30);

    #[test]
    fn a_no_and_a_missing_portal_are_passed_on() {
        for trouble in [Trouble::Refused, Trouble::Failed("no portal".into())] {
            let (answer, asked) = mpsc::channel();
            let (_capture, troubles) = start(asked);
            answer.send(Err(trouble.clone())).unwrap();
            assert_eq!(troubles.recv_timeout(SOON), Ok(trouble));
        }
    }

    #[test]
    fn switched_off_while_the_question_is_open_nothing_more_happens() {
        let (answer, asked) = mpsc::channel();
        let (capture, troubles) = start(asked);
        // Returns although the portal has not answered.
        drop(capture);
        answer.send(Err(Trouble::Refused)).unwrap();
        assert_eq!(
            troubles.recv_timeout(SOON),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_connection_that_is_not_pipewire_is_a_failure() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        drop(theirs);
        let (answer, asked) = mpsc::channel();
        let (_capture, troubles) = start(asked);
        answer.send(Ok(ours.into())).unwrap();
        assert!(matches!(
            troubles.recv_timeout(SOON),
            Ok(Trouble::Failed(_))
        ));
    }

    #[test]
    fn the_formats_asked_for_are_well_formed() {
        for bytes in formats().unwrap() {
            assert!(Pod::from_bytes(&bytes).is_some());
        }
    }
}
