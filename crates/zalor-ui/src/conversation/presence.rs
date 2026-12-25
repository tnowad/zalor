//! Presence in the UI: who is typing, who has read what, and who is active (docs/re/presence.md).
//!
//! Everything here is a function of the model's presence state (`zalor_model::State`) and a
//! clock passed in, so the texts are testable without a window. The painting pieces are called
//! from the header, the chat list, the message log and the composer panel.

use crate::i18n::{t, tf};
use crate::tokens::radius;
use egui::{Color32, Context, Pos2, Rect, Sense, Ui, vec2};
use zalor_model::{
    Activity, ConvId, Conversation, DeliveryStatus, Message, OnlineStatus, ReceiptLabel, State,
    Timestamp, UserId,
};

use crate::model::ModelCore;
use crate::tokens::{space, text as font};
use crate::{avatar, icons, theme, time_fmt};

/// The most items in the seen row under a message, the "+N" chip included (`n=adminConfig.
/// fourAvatarSeen?4:3` in the official client; the config is never set, so 3).
pub const SEEN_ITEMS: usize = 3;
/// The width of a seen avatar (`xxs`) and the chip's height.
const SEEN_AVATAR: f32 = 16.0;
/// Each item overlaps the one before it by this much (`margin-right:-2px`).
const SEEN_OVERLAP: f32 = 2.0;
/// The gap between the last avatar and the "+N" chip (`.totalMem{margin-right:2px}`).
const SEEN_CHIP_GAP: f32 = 2.0;

// ---- texts -----------------------------------------------------------------------------------

/// "Typing…" as "Typing on computer…".
fn on_computer(text: &str) -> String {
    format!("{} {}…", text.trim_end_matches('…'), t("typing.on_pc"))
}

/// What `typers` are doing, e.g. "Lan is typing…", "Lan and Minh are typing…" or "Lan and 2
/// others are typing…". `names` is false for a 1-1 chat's header, where the name is the title.
pub fn typing_text(state: &State, conv: &ConvId, now: Timestamp, names: bool) -> Option<String> {
    let typers = state.typers(conv, now);
    let first = typers.first()?;
    let what = |activity: Activity, plural: bool| match (activity, plural) {
        (Activity::Typing, false) => t("typing.is_typing"),
        (Activity::Typing, true) => t("typing.are_typing"),
        (Activity::SendingFile, false) => t("typing.is_file"),
        (Activity::SendingFile, true) => t("typing.are_files"),
        (Activity::SendingFolder, false) => t("typing.is_folder"),
        (Activity::SendingFolder, true) => t("typing.are_folders"),
    };
    // Mixed activities: say what the first one does.
    let activity = first.activity;
    if !names {
        if first.on_pc && activity == Activity::Typing {
            return Some(on_computer(t("typing.typing")));
        }
        return Some(
            match activity {
                Activity::Typing => t("typing.typing"),
                Activity::SendingFile => t("typing.sending_file"),
                Activity::SendingFolder => t("typing.sending_folder"),
            }
            .to_owned(),
        );
    }
    let name = |u: &UserId| state.display_name(u).to_owned();
    let who = match typers.len() {
        1 => name(&first.user),
        2 => tf(
            "typing.and",
            &[("a", &name(&first.user)), ("b", &name(&typers[1].user))],
        ),
        n => tf(
            "typing.and_others",
            &[("a", &name(&first.user)), ("n", &(n - 1).to_string())],
        ),
    };
    let mut text = format!("{who} {}", what(activity, typers.len() > 1));
    if typers.len() == 1 && first.on_pc && activity == Activity::Typing {
        text = on_computer(&text);
    }
    Some(text)
}

/// "Active now", "Active 5 minutes ago", "Active 2 hours ago", "Active yesterday" or "Active on
/// 3/12/2026" (the official `getLastActiveTimeText`).
pub fn active_text(status: OnlineStatus, now: Timestamp) -> Option<String> {
    match status {
        OnlineStatus::Unknown => None,
        OnlineStatus::Active => Some(t("presence.active_now").to_owned()),
        OnlineStatus::LastSeen(at) => {
            let secs = now.millis().saturating_sub(at.millis()) / 1000;
            Some(if secs < 3600 {
                let m = (secs / 60).max(1);
                if m == 1 {
                    t("presence.minute_ago").to_owned()
                } else {
                    tf("presence.minutes_ago", &[("n", &m.to_string())])
                }
            } else if secs < 86_400 {
                let h = secs / 3600;
                if h == 1 {
                    t("presence.hour_ago").to_owned()
                } else {
                    tf("presence.hours_ago", &[("n", &h.to_string())])
                }
            } else if now.secs().div_euclid(86_400) - at.secs().div_euclid(86_400) <= 1 {
                t("presence.active_yesterday").to_owned()
            } else {
                let date = time_fmt::local_date(at)?;
                tf(
                    "presence.on_date",
                    &[("date", &date.format("%-d/%-m/%Y").to_string())],
                )
            })
        }
    }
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

/// What the status under `m` says, if anything: see [`State::receipt_label`].
pub fn status_kind(state: &State, m: &Message) -> Option<ReceiptLabel> {
    match state.conversation_of_message(m.uid) {
        Some(conv) => state.receipt_label(conv, m),
        // Not in the model (a detached row): the plain status.
        None => Some(match &m.status {
            DeliveryStatus::Pending => ReceiptLabel::Sending,
            DeliveryStatus::Sent => ReceiptLabel::Sent,
            DeliveryStatus::Delivered => ReceiptLabel::Received,
            DeliveryStatus::Seen => ReceiptLabel::Seen,
            DeliveryStatus::Failed { .. } => ReceiptLabel::Failed,
        }),
    }
}

/// The text of the status pill, with its icon (`STATUS_ICONS` of the official client: clock
/// "Sending", check "Sent", double check "Received", warning circle "Failed"). `None` for a
/// read message, which shows avatars instead.
pub fn status_text(label: ReceiptLabel) -> Option<String> {
    let (icon, key) = match label {
        ReceiptLabel::Waiting => (icons::CLOCK, "receipt.waiting"),
        ReceiptLabel::Sending => (icons::CLOCK, "receipt.sending"),
        ReceiptLabel::Sent => (icons::CHECK, "receipt.sent"),
        ReceiptLabel::Received => (icons::CHECKS, "receipt.received"),
        ReceiptLabel::Failed => (icons::WARNING_CIRCLE, "receipt.failed"),
        ReceiptLabel::Seen => return None,
    };
    Some(format!("{icon} {}", t(key)))
}

// ---- frame hooks -----------------------------------------------------------------------------

/// Once per frame: drops finished indicators, schedules the repaint for the next one that runs
/// out (and for the minute the open chat's "Active N minutes ago" changes), and asks for the
/// open 1-1 chat's last-online time when it is not fresh. Repaints nothing when nothing is shown.
pub fn tick(ctx: &Context, core: &mut ModelCore) {
    let now = time_fmt::now();
    core.state_mut().expire_presence(now);
    if let Some(deadline) = core.state().next_presence_deadline() {
        let wait =
            u64::try_from(deadline.millis().saturating_sub(now.millis()).max(0)).unwrap_or(0) + 20;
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
            && crate::gif_anim::window_shown(ctx)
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

/// The green "active" dot at the bottom right of an avatar of `diameter` centred on `center`
/// ([`crate::avatar::Badge::Online`]).
pub fn paint_dot(ui: &Ui, center: Pos2, diameter: f32) {
    crate::avatar::paint_badge(ui, center, diameter, crate::avatar::Badge::Online);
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
        font_id: theme::regular(font::CAPTION),
        color: theme::palette(ui).primary,
        italics: true,
        ..egui::TextFormat::default()
    };
    ui.horizontal(|ui| {
        ui.add_space(space::L);
        let mut job = text_job(&text, &format);
        let room = (ui.available_width() - space::L).max(0.0);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        paint_text(ui.painter(), rect.min, &galley);
    });
}

/// What the seen row shows for `readers` readers: `avatars` avatars, then a "+`extra`" chip when
/// there are more readers than [`SEEN_ITEMS`] (`_getPreviewAvatarRender`: the first `max - 1`
/// avatars and a chip with the other `readers - max + 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeenSlots {
    pub avatars: usize,
    pub extra: usize,
}

pub fn seen_slots(readers: usize, max: usize) -> SeenSlots {
    if readers <= max {
        SeenSlots {
            avatars: readers,
            extra: 0,
        }
    } else {
        SeenSlots {
            avatars: max - 1,
            extra: readers - max + 1,
        }
    }
}

/// The centres of the seen row's items from the right edge `right`: the first reader's avatar
/// is the rightmost (the row is `flex-flow: row-reverse`), each next avatar overlaps it, and the
/// chip, if any, is the leftmost. Returns the avatar centres and the chip's centre and width.
pub fn seen_positions(
    slots: SeenSlots,
    right: f32,
    chip_width: f32,
) -> (Vec<f32>, Option<(f32, f32)>) {
    let step = SEEN_AVATAR - SEEN_OVERLAP;
    let mut x = right;
    let mut avatars = Vec::with_capacity(slots.avatars);
    for _ in 0..slots.avatars {
        avatars.push(x - SEEN_AVATAR / 2.0);
        x -= step;
    }
    let chip = (slots.extra > 0).then(|| {
        // The last avatar's left edge is `overlap` left of where the steps ended.
        let edge = if slots.avatars > 0 {
            x - SEEN_OVERLAP - SEEN_CHIP_GAP
        } else {
            right
        };
        (edge - chip_width / 2.0, chip_width)
    });
    (avatars, chip)
}

/// The tooltip of the seen row: "Seen by:" (and "All" when everybody read it) and the names.
pub fn seen_tooltip(names: &[&str], everyone: bool) -> String {
    let mut title = t("receipt.seen_by").to_owned();
    if everyone {
        title = format!("{title} {}", t("receipt.all"));
    }
    format!("{title}\n{}", names.join("\n"))
}

/// The readers' small avatars at the right end of `row` (the status row under the newest own
/// message), with the readers' names on hover in a group. Nothing for a message nobody read.
/// Returns the area they take (zero wide when none).
pub fn paint_seen_avatars(ui: &Ui, state: &State, message: &Message, row: Rect) -> Rect {
    let empty = Rect::from_min_size(row.right_center(), vec2(0.0, 0.0));
    let Some(conv) = state.conversation_of_message(message.uid) else {
        return empty;
    };
    let readers = state.seen_readers(conv, message);
    if readers.is_empty() {
        return empty;
    }
    let p = theme::palette(ui);
    let slots = seen_slots(readers.len(), SEEN_ITEMS);
    let chip_text = format!("+{}", slots.extra);
    let chip_galley = (slots.extra > 0).then(|| {
        ui.painter()
            .layout_no_wrap(chip_text, theme::regular(font::CAPTION), p.day_pill_text)
    });
    // `min-width:20px; padding:0 4px`.
    let chip_width = chip_galley
        .as_ref()
        .map_or(0.0, |g| (g.size().x + 8.0).max(20.0));
    let (centres, chip) = seen_positions(slots, row.max.x, chip_width);
    let y = row.center().y;
    for (user, x) in readers.iter().zip(&centres) {
        avatar::Avatar::user(state, user).paint(ui, state, Pos2::new(*x, y), SEEN_AVATAR);
    }
    let mut left = centres.last().map_or(row.max.x, |x| x - SEEN_AVATAR / 2.0);
    if let (Some((x, width)), Some(galley)) = (chip, chip_galley) {
        let rect = Rect::from_center_size(Pos2::new(x, y), vec2(width, SEEN_AVATAR));
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(radius::CARD), p.day_pill);
        ui.painter().galley(
            Pos2::new(
                rect.center().x - galley.size().x / 2.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            Color32::PLACEHOLDER,
        );
        left = rect.min.x;
    }
    let area = Rect::from_min_max(
        Pos2::new(left, y - SEEN_AVATAR / 2.0),
        Pos2::new(row.max.x, y + SEEN_AVATAR / 2.0),
    );
    // The official client lists the readers on hover in groups only.
    if state.conversation(conv).is_some_and(Conversation::is_group) {
        let names: Vec<&str> = readers.iter().map(|u| state.display_name(u)).collect();
        // Everyone but the account has read it.
        let everyone = state
            .conversation(conv)
            .is_some_and(|c| matches!(c.kind, zalor_model::ConversationKind::Group { member_count } if usize::try_from(member_count).is_ok_and(|n| readers.len() + 1 == n)));
        ui.interact(
            area,
            ui.scope_id().with(("seen-by", message.uid)),
            Sense::hover(),
        )
        .on_hover_text(seen_tooltip(&names, everyone));
    }
    area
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
            on_pc: false,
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
            status_kind(s, &m)
        };
        assert_eq!(label(&s), Some(ReceiptLabel::Sent));
        assert!(status_text(ReceiptLabel::Sent).unwrap().ends_with("Sent"));
        s.apply(ClientEvent::SeenBy {
            conv: g.clone(),
            msg: MsgId::new("5"),
            users: vec![UserId::new("bo"), UserId::new("cy")],
        });
        // Read: avatars, no pill text.
        assert_eq!(label(&s), Some(ReceiptLabel::Seen));
        assert_eq!(status_text(ReceiptLabel::Seen), None);
        let texts: Vec<_> = [
            ReceiptLabel::Sending,
            ReceiptLabel::Received,
            ReceiptLabel::Failed,
        ]
        .map(|l| status_text(l).unwrap())
        .into();
        assert!(texts[0].ends_with("Sending") && texts[1].ends_with("Received"));
        assert!(texts[2].ends_with("Failed") && texts[2].starts_with(icons::WARNING_CIRCLE));
    }

    #[test]
    fn seen_row_keeps_three_items_with_a_chip_for_the_rest() {
        // `_getPreviewAvatarRender`: up to 3 readers are all shown; 4 or more show 2 avatars
        // and a "+N" chip with N = readers - 3 + 1.
        let slots = |n| {
            let s = seen_slots(n, SEEN_ITEMS);
            (s.avatars, s.extra)
        };
        assert_eq!(slots(1), (1, 0));
        assert_eq!(slots(3), (3, 0));
        assert_eq!(slots(4), (2, 2));
        assert_eq!(slots(7), (2, 5));
        // With the (unset) four-avatar config: 4 shown, 5 give 3 and "+2".
        assert_eq!((seen_slots(4, 4).avatars, seen_slots(4, 4).extra), (4, 0));
        assert_eq!((seen_slots(5, 4).avatars, seen_slots(5, 4).extra), (3, 2));
    }

    #[test]
    fn seen_row_runs_right_to_left_from_the_first_reader() {
        let (avatars, chip) = seen_positions(seen_slots(2, 3), 300.0, 0.0);
        // The first reader is rightmost, the next overlaps it by 2 px; no chip.
        assert_eq!(avatars, [292.0, 278.0]);
        assert_eq!(chip, None);
        // With a chip: the two avatars, then the chip 2 px left of the last avatar.
        let (avatars, chip) = seen_positions(seen_slots(5, 3), 300.0, 20.0);
        assert_eq!(avatars, [292.0, 278.0]);
        // The last avatar spans 270..286; the chip ends 2 px before it at 268.
        assert_eq!(chip, Some((258.0, 20.0)));
        // A single item is just the avatar at the edge.
        assert_eq!(seen_positions(seen_slots(1, 3), 100.0, 0.0).0, [92.0]);
    }

    #[test]
    fn seen_tooltip_says_all_when_everyone_read() {
        assert_eq!(seen_tooltip(&["Bo", "Cy"], false), "Read By:\nBo\nCy");
        assert_eq!(seen_tooltip(&["Bo"], true), "Read By: All\nBo");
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
            on_pc: false,
        });
        let (_, texts) = painted(|ui| typing_bar(ui, &s, &g));
        assert_eq!(texts, ["Bob is typing…"]);
    }

    #[test]
    fn seen_avatars_cap_at_three_items_with_a_count() {
        let (mut s, g, m) = with_group_message();
        let row = Rect::from_min_size(Pos2::new(100.0, 50.0), vec2(300.0, 22.0));
        let (none, _) = painted(|ui| {
            assert!(paint_seen_avatars(ui, &s, &m, row).width() < 0.01);
        });
        assert_eq!(none, 0, "nobody has read it");
        s.apply(ClientEvent::SeenBy {
            conv: g.clone(),
            msg: MsgId::new("5"),
            users: ["al", "bo", "cy", "di"].map(UserId::new).to_vec(),
        });
        let m = s.messages(&g).unwrap().last().unwrap().clone();
        let (_, texts) = painted(|ui| {
            let area = paint_seen_avatars(ui, &s, &m, row);
            assert!((area.max.x - row.max.x).abs() < 0.01, "right-aligned");
            assert!(area.width() > 2.0 * SEEN_AVATAR);
        });
        // Two avatars and the "+2" chip.
        assert!(texts.iter().any(|t| t == "+2"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "+1"), "{texts:?}");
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

    #[test]
    fn typing_on_a_computer_says_so() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(on_computer("Lan is typing…"), "Lan is typing on computer…");
        });
    }
}
