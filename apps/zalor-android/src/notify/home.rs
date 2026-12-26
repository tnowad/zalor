//! What the phone shows of zalor outside the app: the widgets, the shortcuts and the Quick
//! Settings tiles (`HomeSurfaces`), and the links that open the app from there or from another
//! app. What may be shown is `zalor_ui::home_view`'s to say.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use serde_json::{Value, json};
use zalor_model::State as Model;
use zalor_ui::home_view::{
    self, Ask, Home, HomeChat, Options, PinKind, Request, Tile, Unconfirmed,
};
use zalor_ui::i18n::t;
use zalor_ui::notify_rules;
use zalor_ui::{LaunchIntent, ShellRequest, link_intent};

use super::{Java, call_on, hub, model, with_string};

#[derive(Default)]
pub(super) struct State {
    /// Who was signed in at the last call.
    account: Option<String>,
    /// The Java object that fills the widgets and the shortcuts.
    java: Option<Java>,
    /// What Java did not take.
    unconfirmed: Unconfirmed,
    /// What Java was last given.
    shown: Option<Shown>,
    /// When that was looked at.
    looked: Option<Instant>,
    /// A link tapped before the app could take it.
    pub(super) link: Option<LaunchIntent>,
}

struct Shown {
    home: Home,
    /// [`payload`] as it was, without the newly hidden.
    text: String,
    at: Instant,
}

impl State {
    /// The next look is due at once.
    pub(super) fn stale(&mut self) {
        self.looked = None;
    }
}

/// How often the widgets and the shortcuts are brought up to date at most.
const HOME_GAP: Duration = Duration::from_secs(2);
/// After this long the same is given again while connected: the widget shows when it was.
const HOME_BEAT: Duration = Duration::from_mins(10);

/// Signed out: the names leave the home screen.
pub(super) fn signed_out() {
    let _ = home_view::take_requests();
    home_view::set_snooze(0);
    give_home(&Home::default(), &[]);
}

/// Carries out what the screens asked, and gives the phone what it may show now.
pub(super) fn sync(at_once: bool) {
    // Before the activity's Java side is there, nothing could be given to it.
    let Some((model, ..)) = model().filter(|_| hub(|h| h.home.java.is_some())) else {
        return;
    };
    let requests = home_view::take_requests();
    // Another account is looked at without waiting for the next turn.
    let account = model
        .lock()
        .state()
        .account()
        .map(|a| a.user_id.as_str().to_owned());
    let now = Instant::now();
    let due = hub(|h| {
        let due = at_once
            || std::mem::replace(&mut h.home.account, account.clone()) != account
            || !requests.is_empty()
            || h.home
                .looked
                .is_none_or(|at| now.duration_since(at) >= HOME_GAP);
        if due {
            h.home.looked = Some(now);
        }
        due
    });
    if !due {
        return;
    }
    let app_lock = hub(|h| h.prefs.app_lock.clone());
    let passcode_of = |state: &Model| {
        state
            .account()
            .is_some_and(|a| app_lock.get(a.user_id.as_str()).is_some())
    };
    if !requests.is_empty() {
        let pins: Vec<Value> = {
            let core = model.lock();
            let passcode = passcode_of(core.state());
            requests
                .iter()
                .filter_map(|r| request_json(r, core.state(), passcode))
                .collect()
        };
        for pin in pins {
            ask_java(&pin);
        }
    }
    let phone = phone_state();
    home_view::set_snooze(phone["snoozeUntil"].as_i64().unwrap_or(0));
    let placed: Vec<String> = phone["placed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let message_text = phone["messageText"].as_bool().unwrap_or(false);
    let (now_ms, _) = notify_rules::local_now();
    let mutes = hub(|h| h.prefs.mutes.clone());
    let (home, passcode) = {
        let core = model.lock();
        let state = core.state();
        let passcode = passcode_of(state);
        let ask = Ask {
            placed: &placed,
            message_text,
        };
        (
            home_view::home_with(state, &mutes, now_ms, passcode, ask),
            passcode,
        )
    };
    home_view::publish_options(Options {
        locked: passcode,
        message_text,
        snooze_until: phone["snoozeUntil"].as_i64().unwrap_or(0),
        pin_widgets: phone["pinWidgets"].as_bool().unwrap_or(false),
        pin_shortcuts: phone["pinShortcuts"].as_bool().unwrap_or(false),
        add_tiles: phone["addTiles"].as_bool().unwrap_or(false),
    });
    if home_view::replaces(&home, phone["account"].as_str().unwrap_or_default()) {
        give_home(&home, &placed);
    }
}

/// Held while Java is given a state: an older one given again never overtakes a newer.
static GIVING: Mutex<()> = Mutex::new(());

/// True once Java says no name is left that should be gone (HomeSurfaces.home).
fn hand_over(data: &str) -> bool {
    let mut done = false;
    call_on(hub(|h| h.home.java.clone()), "home", |env, object| {
        let data = env.new_string(data)?;
        done = env
            .call_method(
                object,
                jni_str!("home"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&data)],
            )?
            .z()?;
        Ok(())
    });
    done
}

/// Waits and gives again while Java has not taken it: nothing else may happen to make it asked.
fn give_until_done() {
    loop {
        let Some((pause, _)) = hub(|h| h.home.unconfirmed.to_give()) else {
            return;
        };
        std::thread::sleep(pause);
        let _giving = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
        // Read again: a newer state may have gone meanwhile.
        if let Some((_, data)) = hub(|h| h.home.unconfirmed.to_give()) {
            let done = hand_over(&data);
            hub(|h| h.home.unconfirmed.given(&data, done));
        }
    }
}

/// Hands `home` to Java when it differs from what Java has.
fn give_home(home: &Home, asked: &[String]) {
    let text = payload(home, asked).to_string();
    let now = Instant::now();
    let _giving = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    let send = hub(|h| {
        let before = h.home.shown.as_ref();
        // Until Java confirms, every hidden chat is named again.
        let taken = before.filter(|_| !h.home.unconfirmed.is_pending());
        let newly_hidden: Vec<String> = home_view::newly_hidden(taken.map(|b| &b.home), home)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let same = before.is_some_and(|b| {
            b.text == text && !(home.connected && now.duration_since(b.at) >= HOME_BEAT)
        });
        // While one is pending, the thread that waits gives it again.
        if same && (newly_hidden.is_empty() || h.home.unconfirmed.is_pending()) {
            return None;
        }
        h.home.shown = Some(Shown {
            home: home.clone(),
            text: text.clone(),
            at: now,
        });
        Some(newly_hidden)
    });
    let Some(newly_hidden) = send else {
        return;
    };
    let mut data = payload(home, asked);
    data["hidden"] = json!(newly_hidden);
    let data = data.to_string();
    let done = hand_over(&data);
    if hub(|h| h.home.unconfirmed.given(&data, done)) {
        let spawned = std::thread::Builder::new()
            .name("zalor-home-again".into())
            .spawn(give_until_done);
        if spawned.is_err() {
            // The next change or the next start gives it again.
            log::warn!("cannot wait to give the home screen again");
        }
    }
}

/// A picture already on disk, or nothing: the home screen fetches none.
fn picture(url: Option<&str>) -> String {
    url.and_then(zalor_backend::real::cached_picture_path)
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_default()
}

fn chat_json(chat: &HomeChat) -> Value {
    json!({
        "conv": chat.conv.as_str(),
        "name": chat.name,
        "unread": chat.unread,
        "time": chat.time_ms,
        "text": chat.text.as_deref().unwrap_or_default(),
        "avatar": picture(chat.avatar_url.as_deref()),
        "group": chat.group,
    })
}

/// What Java keeps (HomeSurfaces.home), words in the app's language among it.
fn payload(home: &Home, asked: &[String]) -> Value {
    let chats = |list: &[HomeChat]| list.iter().map(chat_json).collect::<Vec<_>>();
    json!({
        "account": home.account,
        "signedIn": home.signed_in,
        "locked": home.locked,
        "counted": home.counted,
        "connected": home.connected,
        "total": home.total,
        "headline": home_view::headline(home),
        "chats": chats(&home.chats),
        "recent": chats(&home.recent),
        "placed": chats(&home.placed),
        "asked": asked,
        "words": {
            "updated": t("home.updated"),
            "stale": t("home.stale"),
            "offline": t("home.offline"),
            "empty": t("home.empty"),
            "locked": t("home.locked"),
            "signedOut": t("home.signed_out"),
            "openToRefresh": t("home.open_to_refresh"),
            "notConnected": t("home.not_connected"),
            "chat": t("home.chat_gone"),
            "newMessage": t("home.new_message"),
            "rowUnread": t("home.row_unread"),
            "chooseChat": t("home.choose_chat"),
            "pinRefused": t("home.pin_refused"),
            "muteTile": t("home.mute_tile"),
            "muteOff": t("home.mute_off"),
            "muteHour": t("home.mute_hour"),
            "muteMorning": t("home.mute_morning"),
        },
    })
}

/// A screen's request as Java takes it; `None` when the chat may not be named.
fn request_json(request: &Request, state: &Model, passcode: bool) -> Option<Value> {
    Some(match request {
        Request::PinList => json!({"what": "list"}),
        Request::Pin { conv, kind } => {
            let chat = home_view::pinnable(state, conv, passcode)?;
            let kind = match kind {
                PinKind::Chat => "chat",
                PinKind::Widget => "widget",
            };
            json!({"what": "pin", "kind": kind, "chat": chat_json(&chat)})
        }
        Request::AddTile(tile) => {
            let tile = match tile {
                Tile::Mute => "mute",
                Tile::Status => "status",
            };
            json!({"what": "tile", "tile": tile})
        }
        Request::MessageText(on) => json!({"what": "messageText", "on": on}),
        Request::Unmute => json!({"what": "unmute"}),
    })
}

fn ask_java(request: &Value) {
    let request = request.to_string();
    call_on(
        hub(|h| h.home.java.clone()),
        "home request",
        |env, object| {
            let request = env.new_string(&request)?;
            env.call_method(
                object,
                jni_str!("request"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&request)],
            )?;
            Ok(())
        },
    );
}

/// What Java keeps and can do (HomeSurfaces.state).
fn phone_state() -> Value {
    let mut state = String::new();
    call_on(hub(|h| h.home.java.clone()), "home state", |env, object| {
        let value = env
            .call_method(
                object,
                jni_str!("state"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        state = env.cast_local::<JString>(value)?.try_to_string(env)?;
        Ok(())
    });
    serde_json::from_str(&state).unwrap_or_default()
}

/// The Quick Settings tile muted or unmuted while the app runs.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HomeSurfaces_nativeSnooze<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    until: i64,
) {
    home_view::set_snooze(until);
    // The settings say so when next looked at.
    hub(|h| h.home.stale());
}

/// A Zalo link another app opened, or an app shortcut.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeLink<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    link: JString<'local>,
) {
    with_string(env, &link, |link| {
        let Some(intent) = launch_of(&link) else {
            return;
        };
        let now = hub(|h| {
            let sender = h.model.as_ref().map(|m| m.1.clone());
            if sender.is_none() {
                h.home.link = Some(intent.clone());
            }
            sender
        });
        // With its activity gone the sender says so: kept for the next one (`start`).
        if let Some(sender) = now
            && !sender.send(ShellRequest::Launch(intent.clone()))
        {
            hub(|h| h.home.link = Some(intent));
        }
    });
}

fn launch_of(link: &str) -> Option<LaunchIntent> {
    home_view::shortcut_link(link).or_else(|| link_intent(link))
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_HomeSurfaces_nativeAttach<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    object: JObject<'local>,
) {
    env.with_env(|env| {
        let java = Java::new(env, &object)?;
        hub(|h| h.home.java = Some(java));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}
