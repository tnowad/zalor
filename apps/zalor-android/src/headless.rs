//! Starting with no window, for `HeadlessStart.java`: the stored [`Gate`], and the JNI entry
//! points of a process no activity has started.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use jni::EnvUnowned;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint};

use crate::gate::{Cause, Gate};
use crate::host::Host;

const FILE: &str = "headless_gate";
/// One reader or writer of the file at a time.
static LOCK: Mutex<()> = Mutex::new(());

fn read(dir: &Path) -> Option<Gate> {
    Gate::parse(&std::fs::read_to_string(dir.join(FILE)).ok()?)
}

fn write(dir: &Path, gate: &Gate) -> std::io::Result<()> {
    let new = dir.join(format!("{FILE}.new"));
    let mut file = std::fs::File::create(&new)?;
    file.write_all(gate.text().as_bytes())?;
    file.sync_all()?;
    std::fs::rename(new, dir.join(FILE))
}

/// Changes the stored gate and writes it if it differs; on disk when this returns.
pub(crate) fn update(dir: &Path, change: impl FnOnce(&mut Gate)) {
    let _one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let before = read(dir);
    let mut gate = before.clone().unwrap_or_default();
    change(&mut gate);
    if before.as_ref() != Some(&gate)
        && let Err(e) = write(dir, &gate)
    {
        log::warn!("cannot note whether zalor may start by itself: {e}");
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn cause(cause: jint) -> Cause {
    match cause {
        2 => Cause::Boot,
        3 => Cause::Wake,
        _ => Cause::Restart,
    }
}

fn allowed(dir: &Path, cause: Cause) -> bool {
    let _one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let why = read(dir).map(|gate| gate.allows(cause, now()));
    if why != Some(Ok(())) {
        log::info!("not starting without a window: {why:?}");
    }
    why == Some(Ok(()))
}

fn path(env: &mut jni::Env<'_>, dir: &JString<'_>) -> jni::errors::Result<PathBuf> {
    Ok(PathBuf::from(dir.try_to_string(env)?))
}

/// Whether a start for `why` would go ahead. Changes nothing.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HeadlessStart_nativeMayStart<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JString<'local>,
    why: jint,
) -> jboolean {
    env.with_env(|env| Ok::<_, jni::errors::Error>(allowed(&path(env, &files)?, cause(why))))
        .resolve::<zalor_ui::jni_policy::Quiet>()
}

/// "Disconnect" was pressed: written first, so that neither a restart nor a boot undoes it,
/// whatever becomes of this process.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HeadlessStart_nativeDisconnected<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JString<'local>,
) {
    env.with_env(|env| {
        update(&path(env, &files)?, |gate| gate.disconnected = true);
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HeadlessStart_nativeRunning<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jboolean {
    crate::runtime::is_running()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HeadlessStart_nativeConnected<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jboolean {
    crate::runtime::is_connected()
}

/// Starts the runtime if this process has none. False if it may not or cannot: the service then
/// stops. Not on the main thread.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HeadlessStart_nativeStart<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    host: JObject<'local>,
    why: jint,
) -> jboolean {
    env.with_env(|env| {
        let host = Host::service(env, &host)?;
        let Some(dir) = host.files_dir() else {
            return Ok(false);
        };
        crate::start_logging_once();
        if !crate::runtime::is_running() {
            let why = cause(why);
            if !allowed(&dir, why) {
                return Ok(false);
            }
            update(&dir, |gate| gate.record(now()));
        }
        Ok::<_, jni::errors::Error>(match crate::runtime::start_headless(&host) {
            Ok(started) => started,
            Err(e) => {
                log::error!("zalor cannot start without a window: {e}");
                false
            }
        })
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}
