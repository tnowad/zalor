//! What the phone shows of zalor outside the app: the widget and the launcher's shortcuts
//! (`HomeSurfaces`), and the links that open the app from there or from another app.

use std::time::{Duration, Instant};

use jni::objects::{JClass, JIntArray, JObject, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_ui::home_view::{self, Home, HomeChat};
use zalor_ui::i18n::{t, tf};
use zalor_ui::notify_rules;
use zalor_ui::{LaunchIntent, ShellRequest, link_intent};

use super::{Java, call_on, hub, model, strings, with_string};

#[derive(Default)]
pub(super) struct State {
    /// The Java object that fills the widget and the shortcuts.
    java: Option<Java>,
    /// What the widget and the launcher were last given.
    shown: Option<(Home, String)>,
    /// When that was looked at.
    looked: Option<Instant>,
    /// A link tapped before the app could take it.
    pub(super) link: Option<LaunchIntent>,
}

impl State {
    /// The next look is due at once.
    pub(super) fn stale(&mut self) {
        self.looked = None;
    }
}

/// Signed out: the names leave the home screen.
pub(super) fn signed_out() {
    give_home(Some((Home::default(), t("home.signed_out").to_owned())));
}

/// How often the widget and the shortcuts are brought up to date at most.
const HOME_GAP: Duration = Duration::from_secs(2);

/// Gives the widget and the launcher what they may show now.
pub(super) fn sync(at_once: bool) {
    // Before the activity's Java side is there, nothing could be given to it.
    let Some((model, ..)) = model().filter(|_| hub(|h| h.home.java.is_some())) else {
        return;
    };
    let now = Instant::now();
    let due = hub(|h| {
        let due = at_once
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
    let (now_ms, _) = notify_rules::local_now();
    let (mutes, app_lock) = hub(|h| (h.prefs.mutes.clone(), h.prefs.app_lock.clone()));
    let home = {
        let core = model.lock();
        let state = core.state();
        let passcode = state
            .account()
            .is_some_and(|a| app_lock.get(a.user_id.as_str()).is_some());
        home_view::home(state, &mutes, now_ms, passcode)
    };
    if home.pending {
        return;
    }
    let headline = if !home.signed_in {
        t("home.signed_out").to_owned()
    } else if home.total == 0 {
        t("home.none").to_owned()
    } else {
        tf("home.unread", &[("n", &home.total.to_string())])
    };
    let shown = Some((home, headline));
    give_home(shown);
}

/// Hands `shown` to Java when it differs from what Java has.
fn give_home(shown: Option<(Home, String)>) {
    let Some((home, headline)) = shown.clone() else {
        return;
    };
    let Some(before) =
        hub(|h| (h.home.shown != shown).then(|| std::mem::replace(&mut h.home.shown, shown)))
    else {
        return;
    };
    let before = before.as_ref().map(|(home, _)| home);
    let newly_hidden = home_view::newly_hidden(before, &home);
    show_home(&home, &headline, &newly_hidden);
}

fn show_home(home: &Home, headline: &str, newly_hidden: &[&str]) {
    let picture = |url: Option<&str>| {
        url.and_then(zalor_backend::real::cached_picture_path)
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let ids = |chats: &[HomeChat]| -> Vec<String> {
        chats.iter().map(|c| c.conv.as_str().to_owned()).collect()
    };
    let unread = ids(&home.unread);
    let names: Vec<&str> = home.unread.iter().map(|c| c.name.as_str()).collect();
    let counts: Vec<i32> = home
        .unread
        .iter()
        .map(|c| i32::try_from(c.unread).unwrap_or(i32::MAX))
        .collect();
    let recent = ids(&home.recent);
    let recent_names: Vec<&str> = home.recent.iter().map(|c| c.name.as_str()).collect();
    let avatars: Vec<String> = home
        .recent
        .iter()
        .map(|c| picture(c.avatar_url.as_deref()))
        .collect();
    call_on(hub(|h| h.home.java.clone()), "home", |env, object| {
        let headline = env.new_string(headline)?;
        let unread: Vec<&str> = unread.iter().map(String::as_str).collect();
        let unread = strings(env, &unread)?;
        let names = strings(env, &names)?;
        let array = JIntArray::new(env, counts.len())?;
        array.set_region(env, 0, &counts)?;
        let recent: Vec<&str> = recent.iter().map(String::as_str).collect();
        let recent = strings(env, &recent)?;
        let recent_names = strings(env, &recent_names)?;
        let avatars: Vec<&str> = avatars.iter().map(String::as_str).collect();
        let avatars = strings(env, &avatars)?;
        let account = env.new_string(&home.account)?;
        let hidden = strings(env, newly_hidden)?;
        env.call_method(
            object,
            jni_str!("home"),
            jni_sig!(
                "(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;[I[Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&account),
                JValue::Object(&hidden),
                JValue::Object(&headline),
                JValue::Object(&unread),
                JValue::Object(&names),
                JValue::Object(&array),
                JValue::Object(&recent),
                JValue::Object(&recent_names),
                JValue::Object(&avatars),
            ],
        )?;
        Ok(())
    });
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
    if link == "zalor://new" {
        return Some(LaunchIntent::NewMessage);
    }
    link_intent(link)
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
