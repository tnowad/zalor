//! How a run ends: what is wound up, and the process exit.
//!
//! The process ends with its activity. winit allows one event loop per process and ignores the
//! activity's `Destroy` event, so `android_main` never returns by itself then, while the
//! android-activity glue's `onDestroy` blocks Java's main thread until it does: the next
//! activity never starts. `ZalorActivity.onDestroy` therefore calls `nativeDestroyed` before the
//! glue's part, which winds up on the main thread and ends the process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use jni::EnvUnowned;
use jni::objects::JClass;
use zalor_ui::diagnostics::crash;

/// How long winding up after the activity may take, short of the 20 seconds after which the
/// system calls a waiting service unresponsive.
const DESTROY_LIMIT: Duration = Duration::from_secs(10);

type WindUp = Box<dyn FnOnce() + Send>;

/// What `run` started and has to be wound up, until someone does.
static WIND_UP: Mutex<Option<WindUp>> = Mutex::new(None);
static PANICKED: AtomicBool = AtomicBool::new(false);

/// Registers how to stop what was started.
pub(crate) fn on_end(wind_up: impl FnOnce() + Send + 'static) {
    *WIND_UP.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(wind_up));
}

/// Winds up, once. A second caller waits until the first is done, so that it does not end the
/// process under it.
pub(crate) fn wind_up() {
    let mut slot = WIND_UP.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(wind_up) = slot.take() {
        wind_up();
    }
}

/// Held by `android_main`: notes a panic that unwinds through it, after which the glue finishes
/// the activity and the crash report has to stay.
pub(crate) struct PanicWatch;

impl Drop for PanicWatch {
    fn drop(&mut self) {
        if std::thread::panicking() {
            PANICKED.store(true, Ordering::SeqCst);
        }
    }
}

/// Ends the process without the C library's exit handlers: they destroy globals that the
/// system's threads (rendering, binder, ours in Java) may still be using, which aborts on some
/// phones. Everything zalor writes is on disk by now.
#[expect(unsafe_code, reason = "_exit is a C function")]
pub(crate) fn end_process(status: i32) -> ! {
    unsafe extern "C" {
        safe fn _exit(status: i32) -> !;
    }
    _exit(status)
}

/// `ZalorActivity.onDestroy`, on the main thread. Does not return.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeDestroyed<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    log::info!("the activity is destroyed: ending the process");
    std::thread::spawn(|| {
        std::thread::sleep(DESTROY_LIMIT);
        log::error!("winding up took too long");
        end_process(1);
    });
    wind_up();
    if !PANICKED.load(Ordering::SeqCst) {
        crash::clean_exit();
    }
    end_process(0);
}
