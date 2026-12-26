//! The notifications of messages, and what their buttons report back. Nothing here logs
//! message text.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;
use std::time::Instant;

use jni::objects::{JClass, JLongArray, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_backend::backup::auto::Work;
use zalor_model::{ConvId, Media, MsgId, Timestamp};
use zalor_ui::i18n;
use zalor_ui::mobile_notify::{
    self, Channel, ConversationSettings, Post, Transfers, Unsent, Withdrawn,
};
use zalor_ui::notify_faces;
use zalor_ui::notify_rules::{self, Rules};
use zalor_ui::{MessageNotice, ShellRequest, ShellStatus};

use super::{FOREGROUND, call_java, hub, model, save_if_changed, strings, with_string};

pub(super) fn arrived(mut notice: MessageNotice, status: &ShellStatus) {
    let Some((model, ..)) = model() else {
        return;
    };
    let app_locks = hub(|h| h.prefs.app_lock.clone());
    let (pending, account, faces) = {
        let core = model.lock();
        let state = core.state();
        let account = state.account().map(|a| a.user_id.as_str().to_owned());
        // With an app lock no picture: it would stay readable after the lock engages.
        let app_lock = account
            .as_deref()
            .is_none_or(|uid| app_locks.get(uid).is_some());
        let faces = notify_faces::faces(state, &notice, app_lock);
        if app_lock {
            notice.picture = None;
            notice.avatar_url = None;
        }
        (state.pending_mute_updates().to_vec(), account, faces)
    };
    let (now_ms, minute) = notify_rules::local_now();
    let locked = zalor_ui::app_lock_ui::is_locked();
    let post = hub(|h| {
        h.account.clone_from(&account);
        let mutes =
            mobile_notify::mutes_with_pending(&h.prefs.mutes, &pending, h.prefs.mutes_synced);
        let mut rules = Rules::from_prefs(&h.prefs);
        rules.mutes = &mutes;
        if !notify_rules::notice_wanted(rules.enabled, status, &notice)
            || !rules.notice_allowed(&notice, now_ms, minute)
        {
            return None;
        }
        let preview = notify_rules::shows_preview(&h.prefs.notify, notice.group);
        let silent = !h.prefs.notify.sound;
        let mut post = h.board.push(notice, preview, locked, Instant::now());
        h.board.set_faces(&mut post, faces);
        Some((post, silent))
    });
    if let Some((post, silent)) = post {
        // The words at once; the pictures follow.
        show(&post, silent);
        if !matches!(post.channel, Channel::Reminder | Channel::Reaction) {
            super::heads::arrived(&post.conv);
        }
        for url in wanted_pictures(&post) {
            want_picture(&url);
        }
    }
}

/// The pictures `post` shows that are not on disk: the newest line's photo and the faces.
fn wanted_pictures(post: &Post) -> Vec<String> {
    let photo = post.lines.last().and_then(|l| l.picture.clone());
    let chat = match &post.face {
        Some(face) => face.missing(&on_disk),
        None => post
            .avatar_url
            .iter()
            .filter(|url| notify_faces::cached(url, &on_disk).is_none())
            .map(|url| notify_faces::thumb(url))
            .collect(),
    };
    let senders = post
        .lines
        .iter()
        .rev()
        .filter_map(|l| l.sender_face.as_ref())
        .flat_map(|s| s.avatar.missing(&on_disk));
    photo.into_iter().chain(chat).chain(senders).collect()
}

/// The file of the picture at `url` in the picture cache.
pub(super) fn on_disk(url: &str) -> Option<String> {
    zalor_backend::real::cached_picture_path(url).and_then(|path| path.to_str().map(str::to_owned))
}

/// Fetches a thumbnail the way the screens do: the same hosts, the same cache.
fn want_picture(url: &str) {
    let Some((model, ..)) = model() else {
        return;
    };
    if !hub(|h| h.pictures.want(url, Instant::now())) {
        return;
    }
    {
        let mut core = model.lock();
        if let Some(command) = core.state_mut().request_media(url) {
            core.dispatch(command);
        }
    }
    pictures_arrived();
}

/// Adds the pictures that are here to their notifications, without a sound. A notification
/// that was dismissed or read meanwhile is no longer on the board and stays away.
pub(super) fn pictures_arrived() {
    let waiting = hub(|h| {
        h.pictures.expire(Instant::now());
        h.pictures.waiting()
    });
    let Some((model, ..)) = model().filter(|_| !waiting.is_empty()) else {
        return;
    };
    // Each notification is shown once however many of its pictures are here: the system
    // drops updates that come too fast.
    let mut again = BTreeMap::new();
    for url in waiting {
        let held = match model.lock().state().media(&url) {
            Some(Media::Pending) => continue,
            Some(Media::Loaded(bytes)) => Some(Some(bytes.clone())),
            Some(Media::Failed) => Some(None),
            None => None,
        };
        // Taken by the screens meanwhile: the cache has it (an encrypted one stays
        // encrypted there, and then shows as no picture).
        let bytes = held.unwrap_or_else(|| {
            zalor_backend::real::cached_picture_path(&url)
                .and_then(|path| std::fs::read(path).ok())
                .map(Into::into)
        });
        let posts = hub(|h| {
            h.pictures.done(&url);
            h.board.with_picture(&url)
        });
        let Some(bytes) = bytes.filter(|b| b.len() <= MAX_PICTURE_BYTES) else {
            continue;
        };
        for post in posts {
            if post
                .lines
                .iter()
                .any(|l| l.picture.as_deref() == Some(url.as_str()))
            {
                give_picture(&post.conv, &url, &bytes);
            }
            again.insert(post.conv.clone(), post);
        }
    }
    // Muted since the words were shown: leave the notifications as they are.
    if zalor_ui::home_view::muted(notify_rules::local_now().0) {
        return;
    }
    let silent = hub(|h| !h.prefs.notify.sound);
    for post in again.into_values() {
        show(&post, silent);
    }
}

/// A thumbnail is far smaller; anything larger is not one.
const MAX_PICTURE_BYTES: usize = 4 * 1024 * 1024;

/// The name Java keeps the picture at `url` under.
fn picture_key(url: &str) -> String {
    let mut hash = std::hash::DefaultHasher::new();
    url.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn give_picture(conv: &ConvId, url: &str, bytes: &[u8]) {
    call_java("picture", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        let key = env.new_string(picture_key(url))?;
        let data = env.byte_array_from_slice(bytes)?;
        env.call_method(
            object,
            jni_str!("picture"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;[B)V"),
            &[
                JValue::Object(&conv),
                JValue::Object(&key),
                JValue::Object(&data),
            ],
        )?;
        Ok(())
    });
}

pub(super) fn withdrawn(gone: &[(ConvId, MsgId)]) {
    for (conv, msg) in gone {
        let change = hub(|h| {
            let silent = !h.prefs.notify.sound;
            h.board.withdraw(conv, msg).map(|change| (change, silent))
        });
        match change {
            Some((Withdrawn::Update(post), silent)) => show(&post, silent),
            Some((Withdrawn::Cancel(conv), _)) => take_down(&conv),
            None => {}
        }
    }
}

pub(super) fn unsent(count: usize, status: &ShellStatus) {
    let Some(change) = hub(|h| h.board.unsent(count, status.visible)) else {
        return;
    };
    // No name and no text, so it says the same on a locked screen.
    let line = match change {
        Unsent::Say(count) => i18n::tf("notify.unsent", &[("n", &count.to_string())]),
        Unsent::TakeDown => String::new(),
    };
    call_java("unsent", |env, object| {
        let line = env.new_string(&line)?;
        env.call_method(
            object,
            jni_str!("unsent"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&line)],
        )?;
        Ok(())
    });
}

fn show(post: &Post, silent: bool) {
    let account = hub(|h| h.account.clone()).unwrap_or_default();
    call_java("show", |env, object| {
        let account = env.new_string(&account)?;
        let conv = env.new_string(post.conv.as_str())?;
        let title = env.new_string(&post.title)?;
        let senders: Vec<&str> = post.lines.iter().map(|l| l.sender.as_str()).collect();
        let texts: Vec<&str> = post.lines.iter().map(|l| l.text.as_str()).collect();
        let senders = strings(env, &senders)?;
        let texts = strings(env, &texts)?;
        let times: Vec<i64> = post.lines.iter().map(|l| l.ts_ms).collect();
        let array = JLongArray::new(env, times.len())?;
        array.set_region(env, 0, &times)?;
        // What is on disk now; the rest is fetched and shown after.
        let avatar = match &post.face {
            Some(face) => face.draw(&on_disk),
            None => post
                .avatar_url
                .as_deref()
                .and_then(|url| notify_faces::cached(url, &on_disk))
                .unwrap_or_default(),
        };
        let avatar = env.new_string(avatar)?;
        let channel = match post.channel {
            Channel::Direct => 0,
            Channel::Group => 1,
            Channel::Mention => 2,
            Channel::Other => 3,
            Channel::Reaction => 4,
            Channel::Reminder => 5,
        };
        let like = env.new_string(post.like.as_ref().map_or("", MsgId::as_str))?;
        let pictures: Vec<String> = post
            .lines
            .iter()
            .map(|l| l.picture.as_deref().map_or_else(String::new, picture_key))
            .collect();
        let pictures: Vec<&str> = pictures.iter().map(String::as_str).collect();
        let pictures = strings(env, &pictures)?;
        let senders_of = post.lines.iter().map(|l| l.sender_face.as_ref());
        let faces: Vec<String> = senders_of
            .clone()
            .map(|s| s.map_or_else(String::new, |s| s.avatar.draw(&on_disk)))
            .collect();
        let faces: Vec<&str> = faces.iter().map(String::as_str).collect();
        let faces = strings(env, &faces)?;
        let people: Vec<&str> = senders_of
            .map(|s| s.map_or("", |s| s.key.as_str()))
            .collect();
        let people = strings(env, &people)?;
        // The system takes it down by itself when all of it has disappeared, app or no app.
        let timeout = post.gone_at().map_or(0, |at| {
            at.saturating_sub(notify_rules::local_now().0).max(1)
        });
        env.call_method(
            object,
            jni_str!("show"),
            jni_sig!(
                "(Ljava/lang/String;Ljava/lang/String;Z[Ljava/lang/String;[Ljava/lang/String;[JZZZILjava/lang/String;ZJLjava/lang/String;Z[Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&conv),
                JValue::Object(&title),
                JValue::Bool(post.group),
                JValue::Object(&senders),
                JValue::Object(&texts),
                JValue::Object(&array),
                JValue::Bool(post.actions),
                JValue::Bool(post.alert),
                JValue::Bool(silent),
                JValue::Int(channel),
                JValue::Object(&avatar),
                JValue::Bool(post.named),
                JValue::Long(timeout),
                JValue::Object(&like),
                JValue::Bool(mobile_notify::show_in_car()),
                JValue::Object(&pictures),
                JValue::Object(&faces),
                JValue::Object(&people),
                JValue::Object(&account),
            ],
        )?;
        Ok(())
    });
}

pub(super) fn cancel_all() {
    call_java("cancelAll", |env, object| {
        env.call_method(object, jni_str!("cancelAll"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Takes a chat's notification away, and its bubble even while it is open. The chat stays:
/// `gone`, for a hidden one, forgets its settings too.
fn take_down(conv: &ConvId) {
    call_java("emptied", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        env.call_method(
            object,
            jni_str!("emptied"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&conv)],
        )?;
        Ok(())
    });
}

pub(super) fn cancel(conv: &ConvId) {
    call_java("cancel", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        env.call_method(
            object,
            jni_str!("cancel"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&conv)],
        )?;
        Ok(())
    });
}

/// A notification button that acts on the model. Returns whether it did.
fn conversation_request(conv: &ConvId, request: ShellRequest) -> bool {
    let Some((model, sender, _)) = model() else {
        return false;
    };
    if !mobile_notify::actionable(
        model.lock().state(),
        conv,
        zalor_ui::app_lock_ui::is_locked(),
    ) {
        return false;
    }
    sender.send(request);
    hub(|h| h.board.remove(conv));
    true
}

/// "Sound and priority" of a chat: the system's settings for it. Runs with the model locked.
pub(super) fn open_settings(chat: &ConversationSettings<'_>) {
    let avatar = chat.avatar.draw(&on_disk);
    call_java("conversationSettings", |env, object| {
        let conv = env.new_string(chat.conv.as_str())?;
        let name = env.new_string(chat.name)?;
        let avatar = env.new_string(avatar)?;
        env.call_method(
            object,
            jni_str!("conversationSettings"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V"),
            &[
                JValue::Object(&conv),
                JValue::Object(&name),
                JValue::Object(&avatar),
                JValue::Bool(chat.group),
            ],
        )?;
        Ok(())
    });
}

/// Follows the files on the way: a progress notification while the app is not in front.
pub(super) fn sync_transfers() {
    let Some((model, ..)) = model() else {
        return;
    };
    let now = if FOREGROUND.load(Ordering::SeqCst) {
        None
    } else {
        let files = mobile_notify::transfers(model.lock().state());
        files
            .map(Progress::Files)
            .or_else(|| hub(|h| h.backup).map(Progress::Backup))
    };
    show_transfers(now);
}

/// What the progress notification is about: files on the way come first.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Progress {
    Files(Transfers),
    Backup(Work),
}

/// Shows `now`, or with `None` takes the progress notification down.
pub(super) fn show_transfers(now: Option<Progress>) {
    // Nothing is remembered before there is a Java object to show it.
    let changed = hub(|h| {
        let changed = h.java.is_some() && h.transfers != now;
        if changed {
            h.transfers = now;
        }
        changed
    });
    if !changed {
        return;
    }
    // A backup says no size and cannot be cancelled.
    let (title, percent, long, cancel) = match now {
        None => (String::new(), -1, false, ""),
        Some(Progress::Files(t)) => {
            let key = if t.sending {
                "notify.sending"
            } else {
                "notify.downloading"
            };
            (
                i18n::tf(key, &[("n", &t.count.to_string())]),
                t.percent.map_or(-1, i32::from),
                t.long,
                i18n::t("notify.cancel"),
            )
        }
        Some(Progress::Backup(work)) => {
            let key = match work {
                Work::Backup => "autobackup.notify_backing_up",
                Work::Restore => "autobackup.notify_restoring",
            };
            (i18n::t(key).to_owned(), -1, false, "")
        }
    };
    call_java("transfers", |env, object| {
        let channel = env.new_string(i18n::t("notify.channel_transfers"))?;
        let title = env.new_string(&title)?;
        let cancel = env.new_string(cancel)?;
        env.call_method(
            object,
            jni_str!("transfers"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;IZ)V"),
            &[
                JValue::Object(&channel),
                JValue::Object(&title),
                JValue::Object(&cancel),
                JValue::Int(percent),
                JValue::Bool(long),
            ],
        )?;
        Ok(())
    });
}

/// "Mute 1 hour": the settings get it at once, for the next notice and the window, and the
/// server is told.
fn mute(conv: &ConvId) -> bool {
    let Some((model, _, waker)) = model() else {
        return false;
    };
    let locked = zalor_ui::app_lock_ui::is_locked();
    if !mobile_notify::actionable(model.lock().state(), conv, locked) {
        return false;
    }
    let (now_ms, _) = notify_rules::local_now();
    let until = hub(|h| {
        h.board.remove(conv);
        let mutes = std::sync::Arc::make_mut(&mut h.prefs.mutes);
        mobile_notify::mute_an_hour(mutes, conv, now_ms)
    });
    {
        let mut core = model.lock();
        let command = core
            .state()
            .mute_command(conv, Some(until), Timestamp(now_ms));
        core.dispatch(command);
    }
    save_if_changed();
    waker.wake();
    true
}

fn like(conv: &ConvId, msg: &MsgId) -> bool {
    let Some((model, _, waker)) = model() else {
        return false;
    };
    let locked = zalor_ui::app_lock_ui::is_locked();
    {
        let mut core = model.lock();
        if !mobile_notify::actionable(core.state(), conv, locked) {
            return false;
        }
        let Some(command) = mobile_notify::like(core.state_mut(), conv, msg) else {
            return false;
        };
        core.dispatch(command);
    }
    hub(|h| h.board.remove(conv));
    waker.wake();
    true
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeMute<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) -> bool {
    with_string(env, &conv, |conv| mute(&ConvId::new(conv)))
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeLike<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
    msg: JString<'local>,
) -> bool {
    env.with_env(|env| {
        let conv = ConvId::new(conv.try_to_string(env)?);
        let msg = MsgId::new(msg.try_to_string(env)?);
        Ok::<_, jni::errors::Error>(like(&conv, &msg))
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeCancelTransfers<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    {
        let mut core = model.lock();
        let commands = mobile_notify::cancel_transfers(core.state_mut());
        core.dispatch_all(commands);
    }
    waker.wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeReply<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
    text: JString<'local>,
) -> bool {
    env.with_env(|env| {
        let conv = ConvId::new(conv.try_to_string(env)?);
        let text = text.try_to_string(env)?;
        let request = ShellRequest::Reply {
            conv: conv.clone(),
            text: text.trim().to_owned(),
        };
        Ok::<_, jni::errors::Error>(!text.trim().is_empty() && conversation_request(&conv, request))
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeMarkRead<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) -> bool {
    with_string(env, &conv, |conv| {
        let conv = ConvId::new(conv);
        conversation_request(&conv.clone(), ShellRequest::MarkRead(conv))
    })
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Notify_nativeDismissed<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) {
    with_string(env, &conv, |conv| {
        hub(|h| h.board.remove(&ConvId::new(conv)));
    });
}
