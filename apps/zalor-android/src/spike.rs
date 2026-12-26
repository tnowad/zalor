//! Spike S3/S4: the journal the "zalor spike log" screen shows, and demo messages sent on a
//! schedule. Throwaway; only meant for the `demo` build.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use jni::EnvUnowned;
use jni::objects::{JClass, JLongArray};
use zalor_model::{
    ClientEvent, ConvId, IncomingMessage, MessageBody, MsgId, Reactions, Timestamp, UserId,
};
use zalor_ui::EventSink;

static EVENTS: Mutex<Option<EventSink>> = Mutex::new(None);
static TIMERS: AtomicBool = AtomicBool::new(false);

fn now_ms() -> i64 {
    UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// One line of the journal (`SpikeLog.java` writes the same file). No message text goes in.
pub(crate) fn journal(text: &str) {
    log::info!("spike: {text}");
    // `HOME` is the app's files directory (`live::use_private_dirs`).
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let file = std::path::Path::new(&home).join("spike.log");
    let line = format!("{}\t{}\t{text}\n", now_ms(), std::process::id());
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(e) = written {
        log::warn!("spike: the journal is not written: {e}");
    }
}

/// What the fake backend reports of its "connections".
pub(crate) fn connection(number: u32, open: bool) {
    let what = if open { "opened" } else { "closed" };
    journal(&format!(
        "backend connection #{number} of this process {what}"
    ));
}

pub(crate) fn set_events(events: EventSink) {
    *EVENTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(events);
}

/// Sends a demo message as if the server had pushed it. The text carries `tag` and `due`, which
/// `SpikeLog.shown` reads back from the notification.
fn deliver(tag: &str, due_ms: i64) -> bool {
    let events = EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let now = now_ms();
    events.is_some_and(|events| {
        events.send(ClientEvent::MessageReceived {
            conv: ConvId::new("lan"),
            message: IncomingMessage {
                server_id: MsgId::new(format!("spike-{tag}-{due_ms}")),
                local_id: None,
                sender: UserId::new("u-lan"),
                ts: Timestamp(now),
                body: MessageBody::Text(format!("spike {tag} @{due_ms}")),
                reactions: Reactions::default(),
            },
        })
    })
}

/// From `SpikeAlarm`: an alarm stands in for the packet that would wake a real connection.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeAlarm_nativeDeliver<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    number: i32,
    due_ms: i64,
) -> bool {
    deliver(&format!("alarm-{number}"), due_ms)
}

/// Messages sent by a timer of the process's own, with nothing to wake the phone: their
/// lateness shows how long the process did not run.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeAlarm_nativeStartTimers<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    dues: JLongArray<'local>,
) {
    let dues = env
        .with_env(|env| {
            let mut all = vec![0_i64; dues.len(env)?];
            dues.get_region(env, 0, &mut all)?;
            Ok::<_, jni::errors::Error>(all)
        })
        .resolve::<zalor_ui::jni_policy::Quiet>();
    if dues.is_empty() || TIMERS.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("zalor-spike-timer".into())
        .spawn(move || {
            for (at, due) in dues.into_iter().enumerate() {
                // The wall clock, looked at again and again: a sleep does not count the time
                // the phone is suspended.
                while now_ms() < due {
                    let left = u64::try_from(due - now_ms()).unwrap_or(0);
                    std::thread::sleep(Duration::from_millis(left.min(30_000)));
                }
                let number = at + 1;
                let sent = deliver(&format!("timer-{number}"), due);
                journal(&format!("timer-{number} fired due={due} sent={sent}"));
            }
            TIMERS.store(false, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        log::warn!("spike: no timer thread: {e}");
    }
}

/// From `ZalorActivity.onDestroy`, before the glue blocks until `android_main` returns.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeDestroying<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    zalor_ui::platform::set_detaching(true);
}
