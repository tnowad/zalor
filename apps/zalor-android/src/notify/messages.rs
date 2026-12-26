//! The notifications of messages, and what their buttons report back. Nothing here logs
//! message text.

use std::time::Instant;

use jni::objects::{JClass, JLongArray, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_model::{ConvId, MsgId};
use zalor_ui::i18n;
use zalor_ui::mobile_notify::{self, Channel, Post, Unsent, Withdrawn};
use zalor_ui::notify_rules::{self, Rules};
use zalor_ui::{MessageNotice, ShellRequest, ShellStatus};

use super::{call_java, hub, model, strings, with_string};

pub(super) fn arrived(notice: MessageNotice, status: &ShellStatus) {
    let Some((model, ..)) = model() else {
        return;
    };
    let pending = model.lock().state().pending_mute_updates().to_vec();
    let (now_ms, minute) = notify_rules::local_now();
    let locked = zalor_ui::app_lock_ui::is_locked();
    let post = hub(|h| {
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
        Some((
            h.board.push(notice, preview, locked, Instant::now()),
            silent,
        ))
    });
    if let Some((post, silent)) = post {
        show(&post, silent);
    }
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
    call_java("show", |env, object| {
        let conv = env.new_string(post.conv.as_str())?;
        let title = env.new_string(&post.title)?;
        let senders: Vec<&str> = post.lines.iter().map(|l| l.sender.as_str()).collect();
        let texts: Vec<&str> = post.lines.iter().map(|l| l.text.as_str()).collect();
        let senders = strings(env, &senders)?;
        let texts = strings(env, &texts)?;
        let times: Vec<i64> = post.lines.iter().map(|l| l.ts_ms).collect();
        let array = JLongArray::new(env, times.len())?;
        array.set_region(env, 0, &times)?;
        // Only a picture already on disk: a notification fetches nothing.
        let avatar = post
            .avatar_url
            .as_deref()
            .and_then(zalor_backend::real::cached_picture_path)
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_default();
        let avatar = env.new_string(avatar)?;
        let channel = match post.channel {
            Channel::Direct => 0,
            Channel::Group => 1,
            Channel::Mention => 2,
            Channel::Other => 3,
        };
        // The system takes it down by itself when all of it has disappeared, app or no app.
        let timeout = post.gone_at().map_or(0, |at| {
            at.saturating_sub(notify_rules::local_now().0).max(1)
        });
        env.call_method(
            object,
            jni_str!("show"),
            jni_sig!(
                "(Ljava/lang/String;Ljava/lang/String;Z[Ljava/lang/String;[Ljava/lang/String;[JZZZILjava/lang/String;ZJ)V"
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

/// Takes a chat's notification away, and its bubble even while it is open.
fn take_down(conv: &ConvId) {
    call_java("gone", |env, object| {
        let conv = env.new_string(conv.as_str())?;
        env.call_method(
            object,
            jni_str!("gone"),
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
