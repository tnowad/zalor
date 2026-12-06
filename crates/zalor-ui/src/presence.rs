//! Presence in the UI: who is typing, who has read what, and who is active (docs/re/presence.md).
//!
//! Everything here is a function of the model's presence state (`zalor_model::State`) and a
//! clock passed in, so the texts are testable without a window. The painting pieces are called
//! from the header, the chat list, the message log and the composer panel.

use egui::{Color32, Context, Pos2, Rect, Sense, Ui, Vec2, vec2};
use zalor_model::{
    Activity, ConvId, Conversation, DeliveryStatus, Message, OnlineStatus, ReceiptLabel, State,
    Timestamp, UserId,
};

use crate::model::ModelCore;
use crate::{avatar, icons, theme, time_fmt};

/// The green of the "active" dot (Zalo's online green).
const ONLINE_GREEN: Color32 = Color32::from_rgb(0x2e, 0xb8, 0x5c);

/// The seen avatars shown under a group message before "+N" (the official client shows 3, or 4
/// when its admin config says so).
const SEEN_AVATARS: usize = 3;
const SEEN_AVATAR: f32 = 16.0;

// ---- texts -----------------------------------------------------------------------------------

/// What `typers` are doing, e.g. "Lan is typing…", "Lan and Minh are typing…" or "Lan and 2
/// others are typing…". `names` is false for a 1-1 chat's header, where the name is the title.
pub fn typing_text(state: &State, conv: &ConvId, now: Timestamp, names: bool) -> Option<String> {
    let typers = state.typers(conv, now);
    let first = typers.first()?;
    let what = |activity: Activity, plural: bool| match (activity, plural) {
        (Activity::Typing, false) => "is typing…",
        (Activity::Typing, true) => "are typing…",
        (Activity::SendingFile, false) => "is sending a file…",
        (Activity::SendingFile, true) => "are sending files…",
        (Activity::SendingFolder, false) => "is sending a folder…",
        (Activity::SendingFolder, true) => "are sending folders…",
    };
    // Mixed activities: say what the first one does.
    let activity = first.activity;
    if !names {
        return Some(
            match activity {
                Activity::Typing => "Typing…",
                Activity::SendingFile => "Sending a file…",
                Activity::SendingFolder => "Sending a folder…",
            }
            .to_owned(),
        );
    }
    let name = |u: &UserId| state.display_name(u).to_owned();
    let who = match typers.len() {
        1 => name(&first.user),
        2 => format!("{} and {}", name(&first.user), name(&typers[1].user)),
        n => format!("{} and {} others", name(&first.user), n - 1),
    };
    Some(format!("{who} {}", what(activity, typers.len() > 1)))
}

/// "Active now", "Active 5 minutes ago", "Active 2 hours ago", "Active yesterday" or "Active on
/// 3/12/2026" (the official `getLastActiveTimeText`).
pub fn active_text(status: OnlineStatus, now: Timestamp) -> Option<String> {
    match status {
        OnlineStatus::Unknown => None,
        OnlineStatus::Active => Some("Active now".to_owned()),
        OnlineStatus::LastSeen(at) => {
            let secs = (now.millis() - at.millis()) / 1000;
            Some(if secs < 3600 {
                let m = (secs / 60).max(1);
                format!("Active {m} minute{} ago", plural(m))
            } else if secs < 86_400 {
                let h = secs / 3600;
                format!("Active {h} hour{} ago", plural(h))
            } else if now.secs().div_euclid(86_400) - at.secs().div_euclid(86_400) <= 1 {
                "Active yesterday".to_owned()
            } else {
                let date = time_fmt::local_date(at)?;
                format!("Active on {}", date.format("%-d/%-m/%Y"))
            })
        }
    }
}

fn plural(n: i64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The header line under the name that presence supplies, and whether it is a typing line (in
/// the accent colour). `None` leaves the usual subtitle (the member count of a group).
pub fn header_line(state: &State, c: &Conversation, now: Timestamp) -> Option<(String, bool)> {
    if let Some(t) = typing_text(state, &c.id, now, c.is_group()) {
        return Some((t, true));
    }
    let peer = state.presence_peer(&c.id)?;
    active_text(state.online_status(peer, now), now).map(|t| (t, false))
}

/// The chat-list preview replacement while someone is typing.
pub fn list_typing(state: &State, conv: &Conversation, now: Timestamp) -> Option<String> {
    typing_text(state, &conv.id, now, conv.is_group())
}

/// The label under the newest own message, with its icon. `None` for a failed send.
pub fn status_label(state: &State, m: &Message) -> Option<String> {
    let label = match state.conversation_of_message(m.uid) {
        Some(conv) => state.receipt_label(conv, m)?,
        // Not in the model (a detached row): the plain status.
        None => match &m.status {
            DeliveryStatus::Pending => ReceiptLabel::Sending,
            DeliveryStatus::Sent => ReceiptLabel::Sent,
            DeliveryStatus::Delivered => ReceiptLabel::Received,
            DeliveryStatus::Seen => ReceiptLabel::Seen,
            DeliveryStatus::Failed { .. } => return None,
        },
    };
    Some(match label {
        ReceiptLabel::Sending => format!("{} Sending", icons::CLOCK),
        ReceiptLabel::Sent => format!("{} Sent", icons::CHECK),
        ReceiptLabel::Received => format!("{} Received", icons::CHECKS),
        ReceiptLabel::Seen => format!("{} Seen", icons::CHECKS),
        ReceiptLabel::SeenBy(n) => format!("{} Seen by {n}", icons::CHECKS),
    })
}

// ---- frame hooks -----------------------------------------------------------------------------

/// Once per frame: drops finished indicators, schedules the repaint for the next one that runs
/// out (and for the minute the open chat's "Active N minutes ago" changes), and asks for the
/// open 1-1 chat's last-online time when it is not fresh. Repaints nothing when nothing is shown.
pub fn tick(ctx: &Context, core: &mut ModelCore) {
    let now = time_fmt::now();
    core.state_mut().expire_presence(now);
    if let Some(deadline) = core.state().next_presence_deadline() {
        let wait = u64::try_from((deadline.millis() - now.millis()).max(0)).unwrap_or(0) + 20;
        ctx.request_repaint_after(std::time::Duration::from_millis(wait));
    }
    if let Some(conv) = core.state().active().cloned() {
        let command = core.state_mut().refresh_last_online(&conv, now);
        core.dispatch_all(command);
        if let Some(peer) = core.state().presence_peer(&conv)
            && matches!(
                core.state().online_status(peer, now),
                OnlineStatus::LastSeen(_)
            )
        {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
        }
    }
}

/// Whether the user is editing the composer this frame: it has focus and text, a deletion, a
/// paste or an IME commit came in.
pub fn composing(ui: &Ui) -> bool {
    let focused = ui.memory(|m| m.has_focus(crate::composer::input_id()));
    focused
        && ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(egui::ImeEvent::Commit(_))
                        | egui::Event::Key {
                            key: egui::Key::Backspace | egui::Key::Delete,
                            pressed: true,
                            ..
                        }
                )
            })
        })
}

// ---- painting --------------------------------------------------------------------------------

/// The green "active" dot at the bottom right of an avatar of `diameter` centred on `center`.
pub fn paint_dot(ui: &Ui, center: Pos2, diameter: f32) {
    let r = (diameter * 0.14).clamp(3.5, 7.0);
    let at = center + Vec2::splat(diameter / 2.0 * std::f32::consts::FRAC_1_SQRT_2) * 0.98;
    let painter = ui.painter();
    painter.circle_filled(at, r + 2.0, theme::palette(ui).surface);
    painter.circle_filled(at, r, ONLINE_GREEN);
}

/// [`paint_dot`] when `conv` is a 1-1 chat whose peer is active (never a special chat).
pub fn dot_for(ui: &Ui, state: &State, conv: &Conversation, center: Pos2, diameter: f32) {
    if let Some(peer) = state.presence_peer(&conv.id)
        && state.online_status(peer, time_fmt::now()) == OnlineStatus::Active
    {
        paint_dot(ui, center, diameter);
    }
}

/// `text` laid out on one line with its emoji (names can have some) drawn from Zalo's sheet by
/// [`paint_text`]. Only for the short presence lines, which are rare and small.
pub fn text_job(text: &str, format: &egui::TextFormat) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    crate::emoji_art::append(&mut job, text, 0.0, format);
    job
}

/// Paints a galley made from [`text_job`] at `pos`, then its emoji.
pub fn paint_text(painter: &egui::Painter, pos: Pos2, galley: &std::sync::Arc<egui::Galley>) {
    let color = galley
        .job
        .sections
        .first()
        .map_or(Color32::PLACEHOLDER, |s| s.format.color);
    painter.galley(pos, galley.clone(), Color32::PLACEHOLDER);
    crate::emoji_art::paint(painter, galley, pos, color);
}

/// The "X is typing…" line above the composer (nothing, and no space, when nobody is).
pub fn typing_bar(ui: &mut Ui, state: &State, conv: &ConvId) {
    let Some(text) = typing_text(state, conv, time_fmt::now(), true) else {
        return;
    };
    let format = egui::TextFormat {
        font_id: theme::regular(12.0),
        color: theme::palette(ui).primary,
        italics: true,
        ..egui::TextFormat::default()
    };
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let galley = ui.painter().layout_job(text_job(&text, &format));
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        paint_text(ui.painter(), rect.min, &galley);
    });
}

/// Small avatars of the members who have read `m`, left of its status pill (`pill`), with "Seen
/// by" and their names on hover. Groups only; a 1-1 chat says "Seen" in the pill.
pub fn paint_seen_avatars(ui: &Ui, state: &State, message: &Message, pill: Rect) {
    let Some(conv) = state.conversation_of_message(message.uid) else {
        return;
    };
    if !state.conversation(conv).is_some_and(Conversation::is_group) {
        return;
    }
    let readers = state.seen_by(conv, message);
    if readers.is_empty() {
        return;
    }
    let shown = readers.len().min(SEEN_AVATARS);
    let extra = readers.len() - shown;
    let step = SEEN_AVATAR - 3.0;
    let mut x = pill.min.x - 6.0 - SEEN_AVATAR / 2.0;
    let y = pill.center().y;
    let p = theme::palette(ui);
    if extra > 0 {
        let at = Pos2::new(x, y);
        ui.painter()
            .circle_filled(at, SEEN_AVATAR / 2.0, p.day_pill);
        ui.painter().text(
            at,
            egui::Align2::CENTER_CENTER,
            format!("+{extra}"),
            theme::regular(9.0),
            p.day_pill_text,
        );
        x -= step;
    }
    for user in readers[..shown].iter().rev() {
        let at = Pos2::new(x, y);
        ui.painter()
            .circle_filled(at, SEEN_AVATAR / 2.0 + 1.0, p.chat_bg);
        avatar::show(
            ui,
            state,
            at,
            SEEN_AVATAR,
            (state.display_name(user), user.as_str()),
            state
                .profile(user)
                .and_then(|profile| profile.avatar_url.as_deref()),
        );
        x -= step;
    }
    let width = pill.min.x - 6.0 - x;
    let area = Rect::from_min_size(
        Pos2::new(x + step / 2.0, y - SEEN_AVATAR / 2.0),
        vec2(width.max(SEEN_AVATAR), SEEN_AVATAR),
    );
    let names: Vec<&str> = readers.iter().map(|u| state.display_name(u)).collect();
    ui.interact(
        area,
        ui.scope_id().with(("seen-by", message.uid)),
        Sense::hover(),
    )
    .on_hover_text(format!("Seen by {}", names.join(", ")));
}

#[cfg(test)]
mod tests {
    use egui::Context;
    use zalor_model::{
        ACTIVE_MS, Account, ClientEvent, Conversation, ConversationKind, IncomingMessage,
        MessageBody, MsgId,
    };

    use super::*;

    fn t(ms: i64) -> Timestamp {
        Timestamp(ms)
    }

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("u:al"),
                ConversationKind::Direct {
                    peer: UserId::new("al"),
                },
                "Alice",
            ),
            Conversation::new(
                ConvId::new("g:t"),
                ConversationKind::Group { member_count: 3 },
                "Team",
            ),
        ]));
        s.apply(ClientEvent::ProfilesLoaded(vec![
            profile("al", "Alice"),
            profile("bo", "Bob"),
            profile("cy", "Cy"),
            profile("di", "Di"),
        ]));
        s
    }

    fn profile(id: &str, name: &str) -> zalor_model::Profile {
        zalor_model::Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: None,
        }
    }

    fn typing(s: &mut State, conv: &str, user: &str, activity: Activity) {
        s.apply(ClientEvent::Typing {
            conv: ConvId::new(conv),
            user: UserId::new(user),
            activity,
            client_id: None,
            at: t(1_000),
        });
    }

    #[test]
    fn typing_texts() {
        let mut s = state();
        let g = ConvId::new("g:t");
        assert_eq!(typing_text(&s, &g, t(0), true), None);
        typing(&mut s, "g:t", "bo", Activity::Typing);
        assert_eq!(
            typing_text(&s, &g, t(2_000), true).as_deref(),
            Some("Bob is typing…")
        );
        typing(&mut s, "g:t", "cy", Activity::Typing);
        assert_eq!(
            typing_text(&s, &g, t(2_000), true).as_deref(),
            Some("Bob and Cy are typing…")
        );
        typing(&mut s, "g:t", "di", Activity::Typing);
        assert_eq!(
            typing_text(&s, &g, t(2_000), true).as_deref(),
            Some("Bob and 2 others are typing…")
        );
        // Expired after the official 10 s.
        assert_eq!(typing_text(&s, &g, t(11_000), true), None);
        typing(&mut s, "u:al", "al", Activity::SendingFile);
        let u = ConvId::new("u:al");
        assert_eq!(
            typing_text(&s, &u, t(2_000), false).as_deref(),
            Some("Sending a file…")
        );
        typing(&mut s, "u:al", "al", Activity::Typing);
        assert_eq!(
            typing_text(&s, &u, t(2_000), false).as_deref(),
            Some("Typing…")
        );
    }

    #[test]
    fn active_texts() {
        let now = t(10 * 86_400_000 + 3_600_000);
        let ago = |ms: i64| active_text(OnlineStatus::LastSeen(t(now.millis() - ms)), now);
        assert_eq!(
            active_text(OnlineStatus::Active, now).as_deref(),
            Some("Active now")
        );
        assert_eq!(active_text(OnlineStatus::Unknown, now), None);
        assert_eq!(ago(5 * 60_000).as_deref(), Some("Active 5 minutes ago"));
        assert_eq!(ago(3_700_000).as_deref(), Some("Active 1 hour ago"));
        assert_eq!(ago(5 * 3_600_000).as_deref(), Some("Active 5 hours ago"));
        assert_eq!(ago(25 * 3_600_000).as_deref(), Some("Active yesterday"));
        assert!(ago(4 * 86_400_000).unwrap().starts_with("Active on "));
    }

    #[test]
    fn header_line_prefers_typing_then_online_state() {
        let mut s = state();
        let c = s.conversation(&ConvId::new("u:al")).unwrap().clone();
        let now = t(5_000_000);
        assert_eq!(header_line(&s, &c, now), None);
        s.apply(ClientEvent::LastOnline {
            users: vec![(UserId::new("al"), t(5_000_000 - ACTIVE_MS + 1))],
        });
        assert_eq!(
            header_line(&s, &c, now),
            Some(("Active now".to_owned(), false))
        );
        typing(&mut s, "u:al", "al", Activity::Typing);
        let now = t(2_000);
        assert_eq!(header_line(&s, &c, now), Some(("Typing…".to_owned(), true)));
        // A group keeps its member count unless someone types.
        let g = s.conversation(&ConvId::new("g:t")).unwrap().clone();
        assert_eq!(header_line(&s, &g, now), None);
    }

    /// A typer's name with an emoji: the emoji goes in hidden sections the sprite sheet paints
    /// over, like message text.
    #[test]
    fn typing_names_draw_emoji_from_the_sheet() {
        let mut s = state();
        s.apply(ClientEvent::ProfilesLoaded(vec![profile("bo", "Bob 😀")]));
        typing(&mut s, "g:t", "bo", Activity::Typing);
        let text = typing_text(&s, &ConvId::new("g:t"), t(2_000), true).unwrap();
        assert_eq!(text, "Bob 😀 is typing…");
        let job = text_job(&text, &egui::TextFormat::default());
        assert_eq!(job.text, text, "characters stay one to one");
        assert!(
            job.sections
                .iter()
                .any(|sec| sec.format.color == Color32::TRANSPARENT),
            "the emoji is left to the sheet"
        );
        let plain = text_job("Typing…", &egui::TextFormat::default());
        assert_eq!(plain.sections.len(), 1, "no emoji, no extra sections");
    }

    /// Official Accounts and My Cloud: no "Active …" line (their own subtitle stays), as the
    /// official client.
    #[test]
    fn special_chats_show_no_online_state() {
        let mut s = state();
        let mut oa = Conversation::new(
            ConvId::new("u:oa"),
            ConversationKind::Direct {
                peer: UserId::new("oa"),
            },
            "Zalo News",
        );
        oa.special = zalor_model::SpecialChat::Official { verified: false };
        s.apply(ClientEvent::ConversationsLoaded(vec![oa]));
        let now = t(5_000_000);
        s.apply(ClientEvent::LastOnline {
            users: vec![(UserId::new("oa"), now)],
        });
        let oa = s.conversation(&ConvId::new("u:oa")).unwrap().clone();
        assert_eq!(header_line(&s, &oa, now), None);
        assert_eq!(s.presence_peer(&oa.id), None);
    }

    #[test]
    fn status_labels_follow_the_seen_marks() {
        let mut s = state();
        let g = ConvId::new("g:t");
        s.apply(ClientEvent::MessageReceived {
            conv: g.clone(),
            message: IncomingMessage {
                server_id: MsgId::new("5"),
                local_id: None,
                sender: UserId::new("me"),
                ts: t(100),
                body: MessageBody::Text("x".into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let label = |s: &State| {
            let m = s.messages(&g).unwrap().last().unwrap().clone();
            status_label(s, &m)
        };
        assert!(label(&s).unwrap().ends_with("Sent"));
        s.apply(ClientEvent::SeenBy {
            conv: g.clone(),
            msg: MsgId::new("5"),
            users: vec![UserId::new("bo"), UserId::new("cy")],
        });
        assert!(label(&s).unwrap().ends_with("Seen by 2"));
    }

    /// What one headless frame of `f` painted: circles and texts.
    fn painted(f: impl FnMut(&mut Ui)) -> (usize, Vec<String>) {
        fn walk(shape: &egui::Shape, circles: &mut usize, texts: &mut Vec<String>) {
            match shape {
                egui::Shape::Circle(_) => *circles += 1,
                egui::Shape::Text(t) => texts.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, circles, texts)),
                _ => {}
            }
        }
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut f = f;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| f(ui));
        out.textures_delta.clear();
        let (mut circles, mut texts) = (0, Vec::new());
        for s in &out.shapes {
            walk(&s.shape, &mut circles, &mut texts);
        }
        (circles, texts)
    }

    fn with_group_message() -> (State, ConvId, Message) {
        let mut s = state();
        let g = ConvId::new("g:t");
        s.apply(ClientEvent::MessageReceived {
            conv: g.clone(),
            message: IncomingMessage {
                server_id: MsgId::new("5"),
                local_id: None,
                sender: UserId::new("me"),
                ts: t(100),
                body: MessageBody::Text("x".into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let m = s.messages(&g).unwrap().last().unwrap().clone();
        (s, g, m)
    }

    #[test]
    fn typing_line_paints_above_the_composer_only_while_typing() {
        let (mut s, g, _) = with_group_message();
        let (_, texts) = painted(|ui| typing_bar(ui, &s, &g));
        assert!(texts.is_empty());
        s.apply(ClientEvent::Typing {
            conv: g.clone(),
            user: UserId::new("bo"),
            activity: Activity::Typing,
            client_id: None,
            at: time_fmt::now(),
        });
        let (_, texts) = painted(|ui| typing_bar(ui, &s, &g));
        assert_eq!(texts, ["Bob is typing…"]);
    }

    #[test]
    fn seen_avatars_cap_at_three_with_a_count() {
        let (mut s, g, m) = with_group_message();
        let pill = Rect::from_min_size(Pos2::new(200.0, 50.0), vec2(60.0, 18.0));
        let (none, _) = painted(|ui| paint_seen_avatars(ui, &s, &m, pill));
        assert_eq!(none, 0, "nobody has read it");
        s.apply(ClientEvent::SeenBy {
            conv: g.clone(),
            msg: MsgId::new("5"),
            users: ["al", "bo", "cy", "di"].map(UserId::new).to_vec(),
        });
        let m = s.messages(&g).unwrap().last().unwrap().clone();
        let (circles, texts) = painted(|ui| paint_seen_avatars(ui, &s, &m, pill));
        // Three avatars with their rings, and the "+1" chip.
        assert!(circles >= 7, "{circles}");
        assert!(texts.iter().any(|t| t == "+1"), "{texts:?}");
    }

    #[test]
    fn online_dot_only_for_an_active_direct_peer() {
        let (mut s, g, _) = with_group_message();
        let direct = s.conversation(&ConvId::new("u:al")).unwrap().clone();
        let group = s.conversation(&g).unwrap().clone();
        let at = Pos2::new(30.0, 30.0);
        assert_eq!(painted(|ui| dot_for(ui, &s, &direct, at, 48.0)).0, 0);
        s.apply(ClientEvent::LastOnline {
            users: vec![(UserId::new("al"), time_fmt::now())],
        });
        assert_eq!(painted(|ui| dot_for(ui, &s, &direct, at, 48.0)).0, 2);
        assert_eq!(painted(|ui| dot_for(ui, &s, &group, at, 48.0)).0, 0);
    }
}
