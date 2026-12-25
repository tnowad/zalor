//! Tests of the window with desktop hooks: notifications, the lock, the tray and launches.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::mutes::press_text;
use super::*;

pub(super) fn with_desktop(rig: Rig) -> (Rig, ShellSender, Rc<RefCell<Recorded>>) {
    let seen = Rc::new(RefCell::new(Recorded::default()));
    let (shell, requests) = shell_channel(&Waker::new());
    let Rig {
        app,
        events,
        rx,
        commands,
    } = rig;
    let app = app.with_desktop(Desktop {
        hooks: Box::new(Record {
            seen: seen.clone(),
            close_to_tray: true,
        }),
        requests,
    });
    (
        Rig {
            app,
            events,
            rx,
            commands,
        },
        shell,
        seen,
    )
}

pub(super) fn conv(id: &str, unread: u32) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Direct {
            peer: UserId::new(id),
        },
        id,
    );
    c.unread = unread;
    c
}

/// The tray count and list leave muted conversations out unless they hold a mention, list at
/// most five, and put the most recently active first.
#[test]
fn the_unread_count_skips_muted_conversations_without_a_mention() {
    let h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    let convs = ["a", "b", "c", "d", "e", "f", "g"]
        .into_iter()
        .zip(1u32..)
        .map(|(id, n)| {
            let mut c = conv(id, n);
            c.last_activity = Timestamp::from_millis(i64::from(n) * 1000);
            c
        })
        .collect();
    rig.events.send(ClientEvent::ConversationsLoaded(convs));
    rig.pump();
    rig.app.shell_logic(&h.ctx);
    let model = rig.app.model.clone();
    let mut core = model.lock();
    let mut mutes = crate::mute::MuteList::default();
    mutes.mute("b", crate::mute::FOREVER);
    mutes.mute("g", crate::mute::FOREVER);
    mutes.mute("a", 5); // ended long ago
    // 1+..+7 = 28; "b" (2) and "g" (7) are muted.
    let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |_| false);
    assert_eq!(count, 28 - 2 - 7);
    let names: Vec<_> = top.iter().map(|u| (u.conv.as_str(), u.count)).collect();
    assert_eq!(names, [("f", 6), ("e", 5), ("d", 4), ("c", 3), ("a", 1)]);
    // A mention in the muted group "g" counts it again.
    let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |c| c.as_str() == "g");
    assert_eq!(count, 28 - 2);
    assert_eq!(top[0].conv.as_str(), "g");
    // A hidden chat is neither counted nor named.
    core.state_mut().apply(zalor_model::ClientEvent::List(
        zalor_model::ListEvent::HiddenSet(vec![ConvId::new("f")]),
    ));
    let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |_| false);
    assert_eq!(count, 28 - 2 - 7 - 6);
    assert!(top.iter().all(|u| u.conv.as_str() != "f"));
}

fn last_status(seen: &Rc<RefCell<Recorded>>) -> ShellStatus {
    seen.borrow().statuses.last().cloned().unwrap()
}

/// Launch intents wait for the sign-in, then open the page, dialog or picker they name.
#[test]
fn launch_intents_wait_for_sign_in_and_then_run() {
    let mut h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    let dir = std::env::temp_dir().join(format!("zalor-launch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.txt");
    std::fs::write(&file, b"x").unwrap();

    assert!(shell.send(ShellRequest::Launch(LaunchIntent::FindPhone(
        "0912345678".into()
    ))));
    assert!(shell.send(ShellRequest::Launch(LaunchIntent::SendFiles(vec![file]))));
    assert!(shell.send(ShellRequest::Raise));
    rig.app.shell_logic(&h.ctx);
    assert_eq!(rig.app.launches.len(), 2, "queued, nothing ran yet");

    rig.signed_in();
    h.frame(&mut rig, vec![]);
    assert!(rig.app.launches.is_empty());
    // Nothing is asked of Zalo until the user says so.
    let found = |sent: &[Command]| {
        sent.iter().any(|c| {
            matches!(
                c,
                Command::Contacts(zalor_model::ContactsCommand::FindByPhone { phone })
                    if phone == "0912345678"
            )
        })
    };
    assert!(rig.app.send_to.is_some(), "the picker is open for the file");
    let before: Vec<_> = rig.commands.try_iter().collect();
    assert!(!found(&before), "{before:?}");
    // The question waits for the picker to close.
    rig.app.drop_send_to();
    h.frame(&mut rig, vec![]);
    press_text(&mut rig, &mut h, crate::i18n::t("linkask.confirm"));
    assert_eq!(rig.app.section(), Section::Contacts);
    let sent: Vec<_> = rig.commands.try_iter().collect();
    assert!(found(&sent), "{sent:?}");
    rig.app.launches.push(LaunchIntent::SendFiles(vec![
        std::env::current_exe().unwrap(),
    ]));
    h.frame(&mut rig, vec![]);
    assert!(rig.app.send_to.is_some());
    rig.events.send(ClientEvent::LoggedOut { reason: None });
    h.frame(&mut rig, vec![]);
    assert!(rig.app.send_to.is_none(), "it does not outlive the account");
    rig.signed_in();
    rig.app.section = Section::Contacts;
    rig.app.launches.push(LaunchIntent::NewMessage);
    h.frame(&mut rig, vec![]);
    assert_eq!(rig.app.section(), Section::Messages);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Files handed over while signed out wait only so long, and never pass to the next account.
#[test]
fn files_waiting_for_a_sign_in_expire() {
    let mut h = Headless::new();
    let mut rig = Rig::new();
    let files = || LaunchIntent::SendFiles(vec![std::env::current_exe().unwrap()]);
    rig.app.launches = vec![files(), LaunchIntent::NewMessage];
    h.frame(&mut rig, vec![]);
    assert_eq!(rig.app.launches.len(), 2, "kept for a while");
    let past = time_fmt::now().millis() - crate::platform::SIGNED_OUT_SHARE_MS;
    rig.app.send_files_since = Some(past);
    h.frame(&mut rig, vec![]);
    assert_eq!(rig.app.launches, [LaunchIntent::NewMessage]);

    // A clock set back does not keep them.
    rig.app.launches = vec![files()];
    rig.app.send_files_since = Some(time_fmt::now().millis() + 60_000);
    h.frame(&mut rig, vec![]);
    assert!(rig.app.launches.is_empty());

    // Expired between the last signed-out frame and the sign-in.
    rig.app.launches = vec![files()];
    rig.app.send_files_since = Some(past);
    rig.signed_in();
    h.frame(&mut rig, vec![]);
    assert!(rig.app.send_to.is_none() && rig.app.launches.is_empty());
}

/// The document window opens, closes to the tray, reopens on a notification click with the
/// conversation open, and quits from the tray; the hooks see each step.
#[test]
fn window_lifecycle_reaches_model_and_hooks() {
    let h = Headless::new();
    let (mut rig, shell, seen) = with_desktop(Rig::new());
    rig.signed_in();
    rig.events.send(ClientEvent::ConversationsLoaded(vec![
        conv("a", 2),
        conv("b", 3),
    ]));
    rig.pump();
    rig.app.shell_logic(&h.ctx);
    assert_eq!(seen.borrow().started, 1);
    assert_eq!(last_status(&seen).unread, 5);
    assert!(rig.app.window_open());
    // Open but not focused yet.
    assert!(!last_status(&seen).attended());
    rig.app.lifecycle.observe(Some(true), Some(false));
    rig.app.sync();
    assert!(last_status(&seen).attended());

    // The user closes the window with close-to-tray on: it is no longer declared.
    let effects = rig.app.lifecycle.close_requested(|| true);
    rig.app.apply_effects(&h.ctx, effects);
    rig.app.sync();
    assert!(!rig.app.window_open() && !rig.app.quitting());
    let status = last_status(&seen);
    assert!(!status.visible && !status.attended());
    assert!(!rig.app.model().lock().state().is_attended());

    // While closed, events are still applied and reported.
    rig.events.send(ClientEvent::MessageReceived {
        conv: ConvId::new("b"),
        message: IncomingMessage {
            server_id: MsgId::new("m1"),
            local_id: None,
            sender: UserId::new("b"),
            ts: Timestamp(1_700_000_000_000),
            body: MessageBody::Text("alo".into()),
            reactions: zalor_model::Reactions::default(),
        },
    });
    rig.pump();
    rig.app.shell_logic(&h.ctx);
    assert_eq!(last_status(&seen).unread, 6);

    // A notification click reopens the window and opens the conversation.
    rig.events.send(nothing_hidden());
    rig.pump();
    assert!(shell.send(ShellRequest::OpenConversation(ConvId::new("b"))));
    rig.app.shell_logic(&h.ctx);
    assert!(rig.app.window_open());
    let status = last_status(&seen);
    assert_eq!((status.unread, status.active), (6, Some(ConvId::new("b"))));
    assert!(status.visible);
    // It is read once the window has the keyboard.
    rig.app.lifecycle.observe(Some(true), Some(false));
    rig.app.sync();
    assert_eq!(last_status(&seen).unread, 2);

    // Quit from the tray.
    assert!(shell.send(ShellRequest::Quit));
    rig.app.shell_logic(&h.ctx);
    assert!(rig.app.quitting());
    eframe::App::on_exit(&mut rig.app);
    assert_eq!(seen.borrow().exiting, 1);
    assert_eq!(rig.commands.try_iter().last(), Some(Command::Shutdown));
}

/// A notification's "Mark as read" and inline reply act on the model without showing the
/// window or opening the conversation.
#[test]
fn the_app_lock_holds_back_a_conversation_asked_for_by_a_notification() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let h = Headless::new();
    let rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 1)]));
    rig.events.send(nothing_hidden());
    rig.pump();
    let (mut rig, shell, _seen) = with_desktop(rig);
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    assert!(rig.app.lock.lock_now("me", &store));

    shell.send(ShellRequest::OpenConversation(ConvId::new("a")));
    rig.app.shell_logic(&h.ctx);
    let model = rig.app.model.clone();
    assert_eq!(model.lock().state().active(), None, "held while locked");

    // Unlocked (here by the passcode going away).
    let who = crate::app_lock_ui::Who::SignedIn("me");
    rig.app.lock.sync(who, &LockStore::default(), 1.0);
    rig.app.shell_logic(&h.ctx);
    assert_eq!(model.lock().state().active(), Some(&ConvId::new("a")));
}

/// A call can be ended from the lock screen, which shows neither who it is nor any chat.
#[test]
fn a_call_can_be_hung_up_from_the_lock_screen() {
    use crate::i18n::t;
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("Quyên", 1)]));
    rig.pump();
    rig.app
        .model()
        .lock()
        .call_intent(|state| state.start_call(&ConvId::new("Quyên")));
    let call = rig
        .app
        .model()
        .lock()
        .state()
        .call()
        .cloned()
        .expect("call");
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(rig.app.lock.lock_now("me", &store));
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);

    let painted = h.painted(&mut rig);
    assert!(painted.contains_key(t("call.hang_up")), "{painted:?}");
    assert!(painted.contains_key(t("call.mute")));
    assert_eq!(call.peer_name, "Quyên");
    assert!(
        !painted.keys().any(|text| text.contains(&call.peer_name)),
        "no name: {painted:?}"
    );
    let at = painted[t("call.hang_up")];
    h.click(&mut rig, at);
    assert!(rig.app.lock.is_locked(), "still locked");
    let ended = rig.app.model().lock().state().call().map(|c| c.phase);
    assert!(
        matches!(ended, None | Some(zalor_model::CallPhase::Ending)),
        "{ended:?}"
    );
}

/// While our camera or screen is being sent behind the lock, the lock screen says so and can
/// stop it; it can start neither again.
#[test]
fn the_lock_screen_shows_and_stops_what_is_being_sent() {
    use crate::i18n::t;
    use zalor_model::app_lock::{LockEntry, LockStore};
    use zalor_model::{CallPhase, ScreenSource};
    for share in [false, true] {
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        for event in [
            ClientEvent::CallStarted {
                call_id: 5,
                conv: ConvId::new("u:1"),
                peer: zalor_model::UserId::new("1"),
                video: true,
            },
            ClientEvent::CallPhase {
                call_id: 5,
                phase: CallPhase::Connected,
                at: time_fmt::now(),
            },
        ] {
            rig.events.send(event);
        }
        rig.pump();
        if share {
            let screen = ScreenSource::Monitor {
                id: 1,
                name: "Built-in".into(),
            };
            let model = rig.app.model();
            model
                .lock()
                .call_intent(|state| state.share_screen(Some(screen)));
        }
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(rig.app.lock.lock_now("me", &store));
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let call = |rig: &Rig| rig.app.model().lock().state().call().cloned().unwrap();
        assert!(call(&rig).camera_on, "locking leaves the camera as it was");

        let (mark, stop) = if share {
            (t("call.lock_sharing_on"), t("call.stop_sharing"))
        } else {
            (t("call.lock_camera_on"), t("call.camera_off"))
        };
        let painted = h.painted(&mut rig);
        assert!(painted.contains_key(mark), "{painted:?}");
        h.click(&mut rig, painted[stop]);
        let after = call(&rig);
        assert!(!after.sharing && !after.camera_on, "{share}");
        assert!(rig.app.lock.is_locked());
        let painted = h.painted(&mut rig);
        for gone in [
            t("call.lock_camera_on"),
            t("call.lock_sharing_on"),
            t("call.camera_on"),
            t("call.camera_off"),
            t("call.stop_sharing"),
        ] {
            assert!(!painted.contains_key(gone), "{gone}: {painted:?}");
        }
    }
}

/// An Accept while the app is locked waits for the unlock: the lock screen says a call is
/// waiting (not from whom), and the call is answered only if it still rings by then.
#[test]
fn accept_on_a_locked_app_waits_for_the_unlock() {
    use crate::i18n::t;
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    // How the wait ends: an unlock, a decline, or the caller giving up.
    for end in ["unlock", "decline", "over"] {
        let mut h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        rig.signed_in();
        rig.events.send(ClientEvent::CallIncoming {
            call_id: 9,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            peer_name: "Quyên".into(),
            video: true,
        });
        rig.pump();
        rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(rig.app.lock.lock_now("me", &store));
        rig.commands.try_iter().for_each(drop);

        shell.send(ShellRequest::AnswerCall { call_id: 9 });
        rig.app.shell_logic(&h.ctx);
        assert!(rig.app.window_open());
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        assert_eq!(rig.commands.try_iter().count(), 0, "not behind the lock");
        let painted = h.painted(&mut rig);
        assert!(painted.contains_key(t("call.lock_waiting")), "{painted:?}");
        assert!(
            !painted.keys().any(|text| text.contains("Quyên")),
            "no name: {painted:?}"
        );

        match end {
            "decline" => h.click(&mut rig, painted[t("call.decline")]),
            "over" => {
                rig.events.send(ClientEvent::CallEnded {
                    call_id: Some(9),
                    conv: ConvId::new("u:lan"),
                    peer: UserId::new("lan"),
                    outgoing: false,
                    video: true,
                    duration_s: 0,
                    ts: Timestamp(1),
                    outcome: zalor_model::CallOutcome::Missed,
                });
                rig.pump();
            }
            _ => {}
        }
        rig.commands.try_iter().for_each(drop);
        // Unlocked (here by the passcode going away).
        rig.app.app_prefs.app_lock = std::sync::Arc::default();
        h.frame(&mut rig, vec![]);
        rig.app.shell_logic(&h.ctx);
        let answered = rig.commands.try_iter().any(|c| c == Command::AnswerCall);
        assert_eq!(answered, end == "unlock", "{end}");
    }
}

/// With no set of hidden chats, the list says so instead of showing a chat, and offers to
/// ask again.
#[test]
fn chats_are_not_listed_until_the_hidden_ones_are_known() {
    use crate::i18n::t;
    use zalor_model::ListEvent;
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    for event in [
        ClientEvent::List(ListEvent::HiddenPending),
        ClientEvent::ConversationsLoaded(vec![conv("Quyên", 3)]),
    ] {
        rig.events.send(event);
    }
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(
        painted.contains_key(t("chats.hidden_checking")),
        "{painted:?}"
    );
    assert!(!painted.keys().any(|text| text.contains("Quyên")));
    let (badge, named) = counted_unread(
        rig.app.model().lock().state(),
        &crate::mute::MuteList::default(),
        0,
    );
    assert_eq!((badge, named.len()), (0, 0));

    rig.events
        .send(ClientEvent::List(ListEvent::HiddenUnavailable));
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(
        painted.contains_key(t("chats.hidden_failed")),
        "{painted:?}"
    );
    assert!(!painted.keys().any(|text| text.contains("Quyên")));
    rig.commands.try_iter().for_each(drop);
    h.click(&mut rig, painted[t("common.retry")]);
    assert!(
        rig.commands
            .try_iter()
            .any(|c| c == Command::LoadConversations)
    );

    rig.events.send(nothing_hidden());
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(painted.keys().any(|text| text.contains("Quyên")));
}

/// Behind the lock, "Mark as read" and the reply of a notification do nothing.
#[test]
fn notification_reply_and_mark_read_are_refused_while_locked() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events.send(nothing_hidden());
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 2)]));
    rig.pump();
    rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(rig.app.lock.lock_now("me", &store));
    rig.commands.try_iter().for_each(drop);
    let reply = ShellRequest::Reply {
        conv: ConvId::new("a"),
        text: "ok".into(),
    };
    for request in [ShellRequest::MarkRead(ConvId::new("a")), reply.clone()] {
        rig.app.conversation_request(&request);
    }
    assert_eq!(rig.commands.try_iter().count(), 0);
    assert_eq!(rig.app.model().lock().state().total_unread(), 2);
    // The same request works unlocked.
    rig.app.lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
    rig.app.conversation_request(&reply);
    assert!(rig.commands.try_iter().count() > 0);
    assert_eq!(rig.app.model().lock().state().total_unread(), 0);
}

/// Behind the lock the call's mute key mutes the microphone and does not open it again.
#[test]
fn a_locked_app_mutes_a_call_and_does_not_unmute_it() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events.send(nothing_hidden());
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 2)]));
    rig.pump();
    let model = rig.app.model().clone();
    {
        let mut core = model.lock();
        let call = core.state_mut().start_call(&ConvId::new("a"));
        core.dispatch_all(call);
    }
    let muted = || model.lock().state().call().map(|c| c.muted);
    assert_eq!(muted(), Some(false), "a call is running");
    rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(rig.app.lock.lock_now("me", &store));
    rig.app.conversation_request(&ShellRequest::ToggleCallMute);
    assert_eq!(muted(), Some(true));
    rig.commands.try_iter().for_each(drop);
    rig.app.conversation_request(&ShellRequest::ToggleCallMute);
    assert_eq!(muted(), Some(true), "stays muted behind the lock");
    assert_eq!(rig.commands.try_iter().count(), 0);
    rig.app.lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
    rig.app.conversation_request(&ShellRequest::ToggleCallMute);
    assert_eq!(muted(), Some(false));
}

/// A failed hidden-chat read can be overridden, with a warning; a hidden chat opened from
/// elsewhere asks for the PIN.
#[test]
fn show_anyway_and_the_pin_question() {
    use crate::i18n::t;
    use zalor_model::ListEvent;
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    for event in [
        ClientEvent::List(ListEvent::HiddenPending),
        ClientEvent::ConversationsLoaded(vec![conv("Quyên", 3)]),
        ClientEvent::List(ListEvent::HiddenUnavailable),
    ] {
        rig.events.send(event);
    }
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(painted.contains_key(t("common.retry")));
    assert!(
        painted.contains_key(t("chats.show_anyway_warning")),
        "{painted:?}"
    );
    h.click(&mut rig, painted[t("chats.show_anyway")]);
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(painted.keys().any(|text| text.contains("Quyên")));

    rig.events
        .send(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "Quyên",
        )])));
    rig.events.send(ClientEvent::List(ListEvent::HiddenPin(Some(
        zalor_model::pin_hash("1234"),
    ))));
    rig.pump();
    rig.app
        .model()
        .lock()
        .state_mut()
        .open_conversation(&ConvId::new("Quyên"));
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    let painted = h.painted(&mut rig);
    assert!(painted.contains_key(t("hidden.open_intro")), "{painted:?}");
    assert!(!painted.keys().any(|text| text.contains("Quyên")));
    h.frame(&mut rig, vec![egui::Event::Text("1234".into())]);
    h.click(&mut rig, painted[t("common.open")]);
    let active = rig.app.model().lock().state().active().cloned();
    assert_eq!(active, Some(ConvId::new("Quyên")));
}

#[test]
fn files_past_the_pickers_limit_are_left_out() {
    let own = std::env::current_exe().unwrap();
    let gone = std::path::PathBuf::from("not-taken");
    let files = vec![own.clone(), gone.clone()];
    let dialog = SendToDialog::new(files.clone());
    assert_eq!(left_out(files.clone(), dialog.as_ref()), [gone]);
    assert_eq!(left_out(files.clone(), None), files);
}

fn nothing_hidden() -> ClientEvent {
    ClientEvent::List(zalor_model::ListEvent::HiddenSet(Vec::new()))
}

/// A notification tapped before the chat list and the hidden chats are in opens its chat
/// when both have arrived, unless the chat is hidden or that takes too long.
#[test]
fn a_notification_waits_for_the_chat_list_and_the_hidden_chats() {
    use zalor_model::ListEvent;
    let h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    let tap = |id: &str| shell.send(ShellRequest::OpenConversation(ConvId::new(id)));
    let apply = |rig: &mut Rig, event: ClientEvent| {
        rig.events.send(event);
        rig.pump();
        rig.app.shell_logic(&h.ctx);
    };
    let loaded =
        |ids: &[&str]| ClientEvent::ConversationsLoaded(ids.iter().map(|i| conv(i, 1)).collect());
    let hidden = |id: &str| ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(id)]));
    let active = |rig: &Rig| rig.app.model().lock().state().active().cloned();

    // Before the session is restored.
    assert!(tap("h"));
    rig.app.shell_logic(&h.ctx);
    rig.signed_in();
    rig.pump();
    // The list is in, but a chat in it may yet turn out to be hidden.
    apply(&mut rig, loaded(&["a", "h"]));
    assert_eq!(active(&rig), None);
    apply(&mut rig, hidden("h"));
    assert_eq!(active(&rig), None, "never opened");
    assert!(rig.app.held_open.is_none());

    assert!(tap("a"));
    rig.app.shell_logic(&h.ctx);
    assert_eq!(active(&rig), Some(ConvId::new("a")));

    // Too late, though nothing drew in between: forgotten.
    assert!(tap("b"));
    rig.app.shell_logic(&h.ctx);
    let waiting = rig.app.held_open.as_mut().and_then(|h| h.waiting.as_mut());
    waiting.expect("waiting").0 -= OPEN_WAIT_MS;
    apply(&mut rig, loaded(&["a", "b", "h"]));
    assert_eq!(active(&rig), Some(ConvId::new("a")));

    // Another account's hidden chats are not this one's.
    apply(&mut rig, ClientEvent::LoggedOut { reason: None });
    rig.signed_in();
    rig.pump();
    assert!(!rig.app.model().lock().state().hidden_known());
}

#[test]
fn notification_buttons_act_without_opening_the_window() {
    let h = Headless::new();
    let (mut rig, shell, seen) = with_desktop(Rig::new());
    rig.signed_in();
    rig.events.send(ClientEvent::ConversationsLoaded(vec![
        conv("a", 2),
        conv("b", 3),
    ]));
    rig.pump();
    rig.app.shell_logic(&h.ctx);
    assert_eq!(last_status(&seen).unread, 5);
    assert_eq!(
        &*last_status(&seen).unread_convs,
        &[ConvId::new("a"), ConvId::new("b")]
    );
    let effects = rig.app.lifecycle.close_requested(|| true);
    rig.app.apply_effects(&h.ctx, effects);
    rig.app.sync();
    assert!(!rig.app.window_open());

    assert!(shell.send(ShellRequest::MarkRead(ConvId::new("a"))));
    rig.app.shell_logic(&h.ctx);
    assert!(
        !rig.app.window_open(),
        "marking read does not show the window"
    );
    assert_eq!(last_status(&seen).unread, 3);
    assert_eq!(&*last_status(&seen).unread_convs, &[ConvId::new("b")]);

    assert!(shell.send(ShellRequest::Reply {
        conv: ConvId::new("b"),
        text: "ok nhé".into(),
    }));
    rig.app.shell_logic(&h.ctx);
    assert!(!rig.app.window_open());
    assert!(rig.app.model().lock().state().active().is_none());
    assert_eq!(last_status(&seen).unread, 0, "a reply counts as reading");
    let sent = rig.commands.try_iter().any(|c| {
        matches!(c, Command::SendText { conv, text, .. }
                if conv == ConvId::new("b") && text == "ok nhé")
    });
    assert!(sent, "the reply goes out through the send path");
}

/// With a model attached to the sender, "Mark as read" and the inline reply are applied by
/// `send` itself: no root pass (no frame) runs between the request and its effect.
#[test]
fn mark_read_and_reply_apply_without_a_frame() {
    let (rig, shell, _seen) = with_desktop(Rig::new());
    rig.signed_in();
    rig.events.send(ClientEvent::ConversationsLoaded(vec![
        conv("a", 2),
        conv("b", 3),
    ]));
    rig.pump();
    shell.attach_model(rig.app.model().clone());
    assert!(shell.send(ShellRequest::MarkRead(ConvId::new("a"))));
    assert_eq!(rig.app.model().lock().state().total_unread(), 3);
    assert!(shell.send(ShellRequest::Reply {
        conv: ConvId::new("b"),
        text: "ok".into(),
    }));
    assert_eq!(rig.app.model().lock().state().total_unread(), 0);
    let texts = rig
        .commands
        .try_iter()
        .filter(|c| matches!(c, Command::SendText { .. }))
        .count();
    assert_eq!(texts, 1, "one reply, one send");
}

/// The share sheet's and dropped files' picker: each chosen chat gets each thing once, through
/// the same commands as the composer's, which the queue takes.
#[test]
fn send_to_sends_to_each_chat_once() {
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events.send(nothing_hidden());
    rig.events.send(ClientEvent::ConversationsLoaded(vec![
        conv("a", 0),
        conv("b", 0),
    ]));
    rig.pump();
    rig.commands.try_iter().for_each(drop);
    let dir = std::env::temp_dir().join(format!("zalor-sendto-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ghi chu.txt");
    std::fs::write(&file, b"abc").unwrap();
    let model = rig.app.model().clone();
    let targets = [ConvId::new("a"), ConvId::new("b")];
    rig.app.send_to_chats(
        &mut model.lock(),
        &targets,
        std::slice::from_ref(&file),
        Some("xem nhé"),
    );
    let _ = std::fs::remove_dir_all(&dir);
    let sent: Vec<_> = rig.commands.try_iter().collect();
    for target in &targets {
        let texts = sent
            .iter()
            .filter(|c| matches!(c, Command::SendText { conv, .. } if conv == target))
            .count();
        let files = sent
            .iter()
            .filter(|c| {
                matches!(c, Command::Attach(zalor_model::AttachCommand::SendFiles { conv, items })
                    if conv == target && items.len() == 1)
            })
            .count();
        assert_eq!((texts, files), (1, 1), "{sent:?}");
    }
}

/// A second launch while the window is closed reopens it.
#[test]
fn activation_while_closed_reopens() {
    let h = Headless::new();
    let (mut rig, shell, seen) = with_desktop(Rig::new());
    rig.app.shell_logic(&h.ctx);
    assert!(shell.send(ShellRequest::Hide));
    rig.app.shell_logic(&h.ctx);
    assert!(!rig.app.window_open());
    assert!(!last_status(&seen).visible);
    assert!(shell.send(ShellRequest::Show));
    rig.app.shell_logic(&h.ctx);
    assert!(rig.app.window_open());
    assert!(last_status(&seen).visible);
}

/// A failed window open stays in the tray when there is one, and Show tries again.
#[test]
fn failed_open_with_tray_stays_running() {
    let h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    let failure = eframe::ViewportOpenFailure {
        viewport_id: document_id(),
        stage: eframe::ViewportOpenStage::Surface,
        error: eframe::Error::UnsupportedConfiguration("test".into()),
    };
    eframe::App::on_viewport_open_failed(&mut rig.app, &failure);
    rig.app.shell_logic(&h.ctx);
    assert!(!rig.app.window_open() && !rig.app.quitting());
    shell.send(ShellRequest::Show);
    rig.app.shell_logic(&h.ctx);
    assert!(rig.app.window_open());
}

/// A second launch or a notification click brings its activation token to the open window; a
/// request without one does not, and a stale token is not reused.
#[test]
fn activation_tokens_reach_the_window_with_the_request_that_raises_it() {
    let h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    let recorder = crate::activation::tests::Recorder::default();
    rig.app.activator = Box::new(recorder.clone());
    let got = || recorder.0.lock().unwrap().clone();

    shell.send_activated(Some("tok-launch".into()), ShellRequest::Raise);
    rig.app.shell_logic(&h.ctx);
    assert_eq!(got(), [(document_id(), "tok-launch".to_owned())]);

    shell.send_activated(
        Some("tok-click".into()),
        ShellRequest::OpenConversation(ConvId::new("a")),
    );
    rig.app.shell_logic(&h.ctx);
    assert_eq!(got().len(), 2);
    assert_eq!(got()[1].1, "tok-click");

    // The tray has no token: urgency only, nothing presented.
    shell.send(ShellRequest::Raise);
    shell.send(ShellRequest::Show);
    // A token with a request that does not show the window is not kept for the next one.
    shell.send_activated(
        Some("tok-stale".into()),
        ShellRequest::MarkRead(ConvId::new("a")),
    );
    shell.send(ShellRequest::Show);
    // An unusable token is not sent at all.
    shell.send_activated(Some("bad\ntoken".into()), ShellRequest::Raise);
    rig.app.shell_logic(&h.ctx);
    assert_eq!(got().len(), 2);
}

/// The window's title carries the unread count, and the mute shortcut does nothing outside a
/// call.
#[test]
fn the_title_counts_unread_and_the_mute_key_needs_a_call() {
    let mut h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    rig.signed_in();
    let plain = rig.app.title();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 3)]));
    assert!(shell.send(ShellRequest::ToggleCallMute));
    h.frame(&mut rig, vec![]);
    rig.app.shell_logic(&h.ctx);
    assert_eq!(rig.app.title(), format!("(3) {plain}"));
    assert!(rig.app.model.lock().state().call().is_none());
}

/// A link from outside sends nothing by itself: two in a row are asked about one by one, a
/// refused one is forgotten, a group link only fills its dialog, and behind the lock or after a
/// sign-out nothing is asked.
#[test]
fn links_from_outside_ask_before_anything_is_sent() {
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    h.frame(&mut rig, vec![]);
    let _ = rig.commands.try_iter().count();
    let looked_up = |rig: &Rig| -> Vec<String> {
        rig.commands
            .try_iter()
            .filter_map(|c| match c {
                Command::Contacts(zalor_model::ContactsCommand::FindByPhone { phone }) => {
                    Some(phone)
                }
                Command::GroupAdmin(c) => Some(format!("{c:?}")),
                _ => None,
            })
            .collect()
    };
    rig.app.launches = vec![
        LaunchIntent::FindPhone("0911111111".into()),
        LaunchIntent::FindPhone("0922222222".into()),
    ];
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    press_text(&mut rig, &mut h, crate::i18n::t("common.cancel"));
    h.frame(&mut rig, vec![]);
    assert_eq!(looked_up(&rig), Vec::<String>::new());
    press_text(&mut rig, &mut h, crate::i18n::t("linkask.confirm"));
    assert_eq!(looked_up(&rig), ["0922222222"]);

    rig.app.launches = vec![LaunchIntent::JoinGroup("https://zalo.me/g/abc".into())];
    h.frame(&mut rig, vec![]);
    h.frame(&mut rig, vec![]);
    assert_eq!(looked_up(&rig), Vec::<String>::new());

    let asked = |h: &mut Headless, rig: &mut Rig| {
        h.frame(rig, vec![]);
        h.frame(rig, vec![]);
        h.painted(rig)
            .contains_key(crate::i18n::t("linkask.confirm"))
    };
    let mut store = zalor_model::app_lock::LockStore::default();
    store.set(
        "me",
        zalor_model::app_lock::LockEntry::with_iterations("1234", [3; 16], 20),
    );
    rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(rig.app.lock.lock_now("me", &store));
    rig.app.launches = vec![LaunchIntent::FindPhone("0933333333".into())];
    assert!(!asked(&mut h, &mut rig), "not on the lock screen");
    assert_eq!(rig.app.launches.len(), 1);
    assert_eq!(looked_up(&rig), Vec::<String>::new());

    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.app.launches = vec![LaunchIntent::FindPhone("0944444444".into())];
    assert!(!asked(&mut h, &mut rig), "not while signed out");
    rig.signed_in();
    assert!(asked(&mut h, &mut rig));
    assert_eq!(looked_up(&rig), Vec::<String>::new());
}

/// The root window keeps its title while it is hidden in the tray, so a count that changes
/// then has to reach it: nothing sends it again when the window is shown.
#[test]
fn a_hidden_window_gets_the_new_count_too() {
    let mut h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    // X11: the window is the root viewport, hidden rather than closed.
    rig.app.lifecycle = Lifecycle::new(Surface::Root { can_hide: true });
    rig.signed_in();
    h.frame(&mut rig, vec![]);
    let plain = rig.app.title();
    assert!(shell.send(ShellRequest::Hide));
    rig.app.shell_logic(&h.ctx);
    assert!(!rig.app.lifecycle.is_open());
    let _ = h.ctx.run_ui(egui::RawInput::default(), |_| {});
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 3)]));
    rig.pump();
    rig.app.shell_logic(&h.ctx);
    let mut output = h.ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let sent = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(
        sent.contains(&egui::ViewportCommand::Title(format!("(3) {plain}"))),
        "{sent:?}"
    );
}

/// Picture in picture floats over other apps and the recent ones: a hidden chat's call and a
/// locked app name nobody there.
#[test]
fn picture_in_picture_names_nobody_who_is_hidden_or_behind_the_lock() {
    use zalor_model::ListEvent;
    use zalor_model::app_lock::{LockEntry, LockStore};
    for locked in [false, true] {
        let h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("Quyên", 1)]));
        rig.pump();
        let model = rig.app.model().clone();
        model
            .lock()
            .call_intent(|state| state.start_call(&ConvId::new("Quyên")));
        let painted = |rig: &mut Rig| {
            let mut out = h.ctx.run_ui(egui::RawInput::default(), |ui| {
                rig.app.picture_in_picture(ui, &mut model.lock());
            });
            // No renderer here; the fork asserts that texture deltas are consumed.
            out.textures_delta.clear();
            format!("{:?}", super::painted_texts(&out.shapes))
        };
        model.lock().video().set_unseen(true);
        assert!(painted(&mut rig).contains("Quyên"));
        assert!(
            !model.lock().video().unseen(),
            "the small window shows them"
        );
        if locked {
            let mut store = LockStore::default();
            store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
            assert!(rig.app.lock.lock_now("me", &store));
        } else {
            model
                .lock()
                .apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
                    "Quyên",
                )])));
        }
        let text = painted(&mut rig);
        assert!(
            !text.contains("Quyên") && text.contains("Zalo"),
            "{locked}: {text}"
        );
    }
}

/// Closed to the tray with nothing happening, no frame asks for another.
#[test]
fn in_the_tray_nothing_is_drawn() {
    let mut h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    rig.app.lifecycle = Lifecycle::new(Surface::Root { can_hide: true });
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 3)]));
    rig.pump();
    h.frame(&mut rig, vec![]);
    assert!(shell.send(ShellRequest::Hide));
    rig.app.shell_logic(&h.ctx);
    assert!(!rig.app.lifecycle.is_open());
    let mut next = std::time::Duration::ZERO;
    for _ in 0..5 {
        rig.app.shell_logic(&h.ctx);
        let mut output = h.ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        next = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    }
    assert!(next > std::time::Duration::from_secs(60), "{next:?}");
}
