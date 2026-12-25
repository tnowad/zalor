//! The suggestion popup above the input: `@` mentions in groups and `/` quick messages.
//!
//! [`trigger`] finds what the caret is typing; [`mention_candidates`] and [`quick_candidates`]
//! filter; [`popup`] draws the list. Keys (Up, Down, Enter, Tab, Escape) are taken by the
//! composer before the text edit sees them.

use crate::i18n::t;
use crate::input_mode;
use crate::tokens::space;
use crate::tokens::{radius, size, text};
use std::ops::Range;

use egui::{Sense, Ui, vec2};
use zalor_model::group_admin::Action;
use zalor_model::text::fold_vietnamese;
use zalor_model::{ConvId, Mention, MentionKind, State};

use super::draft::MentionSpan;
use crate::writing::placeholders::{self, Filled};

/// What the caret is in the middle of typing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerKind {
    Mention,
    Quick,
    /// `:name`.
    Emoji,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    /// Characters from the `@` or `/` to the caret.
    pub range: Range<usize>,
    pub query: String,
}

zalo_redact::redacted_debug!(
    struct Trigger {}
);

/// Longest query (characters) a trigger is looked for over.
const MAX_QUERY: usize = 40;

/// The `@query` or `/query` that ends at `caret` (characters), if any. `@` needs a line start
/// or whitespace before it and may be followed by up to three words; `/` needs the same before
/// it and one word after it that does not start with `-` (so `/-heart` stays an emoticon).
pub fn trigger(text: &str, caret: usize, mentions: &[MentionSpan], group: bool) -> Option<Trigger> {
    let chars: Vec<char> = text.chars().collect();
    let caret = caret.min(chars.len());
    let lo = caret.saturating_sub(MAX_QUERY + 1);
    for at in (lo..caret).rev() {
        let c = chars[at];
        if c == '\n' {
            return None;
        }
        if c != '@' && c != '/' && c != ':' {
            continue;
        }
        if at > 0 && !chars[at - 1].is_whitespace() {
            continue;
        }
        if mentions.iter().any(|m| m.range.contains(&at)) {
            return None;
        }
        let query: String = chars[at + 1..caret].iter().collect();
        return match c {
            // Two letters at least, so that `:d` stays an emoticon.
            ':' if query.chars().count() >= 2 && query.chars().all(char::is_alphanumeric) => {
                Some(Trigger {
                    kind: TriggerKind::Emoji,
                    range: at..caret,
                    query,
                })
            }
            // At the start of a message `@` also offers the commands, in 1-1 chats too.
            '@' if (group || (at == 0 && super::command::matches(&query)))
                && query.split(' ').count() <= 3
                && !query.starts_with(' ') =>
            {
                Some(Trigger {
                    kind: TriggerKind::Mention,
                    range: at..caret,
                    query,
                })
            }
            '/' if !query.contains(char::is_whitespace) && !query.starts_with('-') => {
                Some(Trigger {
                    kind: TriggerKind::Quick,
                    range: at..caret,
                    query,
                })
            }
            _ => None,
        };
    }
    None
}

/// One row of the popup.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The member uid ([`Mention::ALL_UID`] for `@All`), or the quick message id.
    pub id: String,
    /// What is inserted after `@` (mentions) or the keyword (quick messages).
    pub name: String,
    /// Second line: the quick message's text.
    pub detail: String,
    pub kind: MentionKind,
    pub avatar: Option<String>,
}

zalo_redact::redacted_debug!(
    struct Candidate {}
);

/// Most members in a group for everyone to `@All` (PC `maxMemberMentionAll` default).
pub const MAX_MEMBERS_MENTION_ALL: usize = 99;

/// Whether the account may mention `@All` in `conv`: the owner and admins always, others in
/// groups of at most [`MAX_MEMBERS_MENTION_ALL`] members that are not communities
/// (docs/re/rich-text.md §3).
pub fn may_mention_all(state: &State, conv: &ConvId) -> bool {
    let Some(me) = state.account().map(|a| &a.user_id) else {
        return false;
    };
    let Some(m) = state.composer().members(conv) else {
        return false;
    };
    m.owner.as_ref() == Some(me)
        || m.admins.contains(me)
        || (!state.is_community(conv) && m.members.len() <= MAX_MEMBERS_MENTION_ALL)
}

/// Members of `conv` matching `query`, names that start with it first; `@All` first when it
/// is allowed and matches.
pub fn mention_candidates(state: &State, conv: &ConvId, query: &str) -> Vec<Candidate> {
    let me = state.account().map(|a| a.user_id.clone());
    let q = fold_vietnamese(query.trim());
    let mut out = Vec::new();
    if may_mention_all(state, conv)
        && (q.is_empty() || "all".starts_with(&q) || "tat ca".starts_with(&q))
    {
        out.push(Candidate {
            id: Mention::ALL_UID.to_owned(),
            // Zalo's own text for it, whatever the language (docs/re/rich-text.md §3).
            name: ALL_NAME.to_owned(),
            detail: t("composer.mention_all_tip").to_owned(),
            kind: MentionKind::All,
            avatar: None,
        });
    }
    let Some(members) = state.composer().members(conv) else {
        return out;
    };
    let mut found: Vec<(bool, Candidate)> = members
        .members
        .iter()
        .filter(|u| Some(*u) != me.as_ref())
        // With the member list hidden, only the owner and deputies can be notified.
        .filter(|u| state.may(conv, Action::ViewMembers) || state.role_of(conv, u).is_admin())
        .filter_map(|u| {
            let name = state.display_name(u).to_owned();
            let folded = fold_vietnamese(&name);
            let prefix = folded.starts_with(&q) || folded.split(' ').any(|w| w.starts_with(&q));
            (q.is_empty() || folded.contains(&q)).then(|| {
                (
                    prefix,
                    Candidate {
                        id: u.as_str().to_owned(),
                        name,
                        detail: String::new(),
                        kind: MentionKind::User,
                        avatar: state.profile(u).and_then(|p| p.avatar_url.clone()),
                    },
                )
            })
        })
        .collect();
    found.sort_by_cached_key(|(score, c)| {
        (
            std::cmp::Reverse(*score),
            zalor_model::text::sort_key(&c.name),
        )
    });
    out.extend(found.into_iter().map(|(_, c)| c));
    out
}

/// A quick message's text for `conv`: `{name}` is the person written to, left as it is in a
/// group, `{me}` the account's own name, and the rest of [`crate::writing::placeholders`].
pub(crate) fn fill_placeholders(state: &State, conv: &ConvId, text: &str, now_ms: i64) -> Filled {
    let person = state.conversation(conv).filter(|c| !c.is_group());
    let me = state.account().map(|a| a.display_name.as_str());
    let name = person.map(|c| c.name.as_str());
    placeholders::fill(text, name, me, now_ms)
}

/// The id of an emoji row: `name` is the emoji, `detail` its words.
pub const EMOJI_ID: &str = "emoji";
/// Most emoji offered for one `:name`.
const MAX_EMOJI: usize = 12;

/// Emoji matching `query`, the recently used first.
pub fn emoji_candidates(query: &str, recent: &[String], vietnamese: bool) -> Vec<Candidate> {
    let mut found = crate::emoji_picker::search(query);
    found.sort_by_key(|e| recent.iter().position(|r| r == e).unwrap_or(usize::MAX));
    found
        .into_iter()
        .take(MAX_EMOJI)
        .map(|e| Candidate {
            id: EMOJI_ID.to_owned(),
            name: e.to_owned(),
            detail: crate::emoji_picker::name_of(e, vietnamese).to_owned(),
            kind: MentionKind::User,
            avatar: None,
        })
        .collect()
}

/// Quick messages whose keyword matches `query` (prefix matches first).
pub fn quick_candidates(state: &State, query: &str) -> Vec<Candidate> {
    let q = fold_vietnamese(query);
    // The account's on the server, then those on this device.
    let list = state.composer().quick_messages().unwrap_or_default();
    let server = list.iter().map(|m| (m.id.to_string(), &m.keyword, &m.text));
    let own = state.writing().quick.iter();
    let own = own.map(|m| (format!("own_{}", m.id), &m.keyword, &m.text));
    let mut found: Vec<(bool, Candidate)> = server
        .chain(own)
        .filter_map(|(id, keyword, text)| {
            let k = fold_vietnamese(keyword);
            (k.contains(&q) || fold_vietnamese(text).contains(&q)).then(|| {
                (
                    k.starts_with(&q),
                    Candidate {
                        id,
                        name: keyword.clone(),
                        detail: text.clone(),
                        kind: MentionKind::User,
                        avatar: None,
                    },
                )
            })
        })
        .collect();
    found.sort_by_key(|c| std::cmp::Reverse(c.0));
    found.into_iter().map(|(_, c)| c).collect()
}

const ROW: f32 = 44.0;
/// What follows the `@` of an `@All` mention.
const ALL_NAME: &str = "All";
/// Rows shown before the list scrolls.
const MAX_ROWS: usize = 6;

/// Draws the popup with its bottom-left corner at `anchor`. `selected` is the highlighted row
/// (hover moves it). Returns the clicked row.
#[allow(clippy::too_many_lines)] // one row is drawn by hand
pub fn popup(
    ui: &Ui,
    state: &State,
    anchor: egui::Pos2,
    width: f32,
    title: &str,
    candidates: &[Candidate],
    selected: &mut usize,
) -> Option<usize> {
    let p = crate::theme::palette(ui);
    let mut clicked = None;
    let row_height = input_mode::target(ui.ctx(), ROW);
    let rows = f32::from(u8::try_from(candidates.len().clamp(1, MAX_ROWS)).unwrap_or(6));
    let room = (anchor.y - ui.ctx().content_rect().top() - 40.0).max(row_height);
    let list = (rows * row_height).min(room);
    let height = list + 28.0;
    let width = width.min(ui.ctx().content_rect().width() - 2.0 * space::L);
    egui::Area::new(egui::Id::unique("zalor-composer-suggest"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor - vec2(0.0, height + 8.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width);
                ui.label(egui::RichText::new(title).small().color(p.text_secondary));
                if candidates.is_empty() {
                    crate::components::note::muted(ui, t("common.no_matches"));
                    return;
                }
                let scrolled = egui::ScrollArea::vertical()
                    .max_height(list)
                    .show(ui, |ui| {
                        for (i, c) in candidates.iter().enumerate() {
                            let (rect, r) =
                                ui.allocate_exact_size(vec2(width, row_height), Sense::click());
                            crate::components::named_choice(&r, i == *selected, || {
                                format!("{} {}", c.name, c.detail)
                            });
                            if r.hovered() {
                                *selected = i;
                            }
                            if i == *selected {
                                ui.painter()
                                    .rect_filled(rect, radius::SMALL, p.row_selected);
                                r.scroll_to_me(None);
                            }
                            let center = egui::pos2(rect.min.x + 22.0, rect.center().y);
                            if c.id == EMOJI_ID {
                                let side = egui::Rect::from_center_size(center, vec2(24.0, 24.0));
                                crate::emoji_art::sprite(ui, &c.name, &c.name, side, 24.0);
                                let x = rect.min.x + 46.0;
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    c.detail.clone(),
                                    crate::theme::regular(text::BODY),
                                    p.text,
                                );
                                job.wrap =
                                    egui::text::TextWrapping::truncate_at_width(width - 56.0);
                                let g = ui.painter().layout_job(job);
                                let at = egui::pos2(x, rect.center().y - g.size().y / 2.0);
                                ui.painter().galley(at, g, p.text);
                                if r.clicked() {
                                    clicked = Some(i);
                                }
                                continue;
                            }
                            if c.kind == MentionKind::All {
                                ui.painter().circle_filled(center, 16.0, p.primary_fill);
                                ui.painter().text(
                                    center,
                                    egui::Align2::CENTER_CENTER,
                                    super::icons::AT,
                                    egui::FontId::proportional(size::ICON),
                                    p.on_primary,
                                );
                            } else if c.detail.is_empty() {
                                crate::avatar::show(
                                    ui,
                                    state,
                                    center,
                                    32.0,
                                    (&c.name, c.id.as_str()),
                                    c.avatar.as_deref(),
                                );
                            } else {
                                ui.painter().text(
                                    center,
                                    egui::Align2::CENTER_CENTER,
                                    crate::icons::LIGHTNING,
                                    egui::FontId::proportional(size::ICON),
                                    p.primary,
                                );
                            }
                            let x = rect.min.x + 46.0;
                            let label = if c.id.starts_with("cmd_") || c.kind == MentionKind::All {
                                format!("@{}", c.name)
                            } else if c.detail.is_empty() {
                                c.name.clone()
                            } else {
                                format!("/{}", c.name)
                            };
                            let name_y = if c.detail.is_empty() {
                                rect.center().y
                            } else {
                                rect.center().y - 8.0
                            };
                            ui.painter().text(
                                egui::pos2(x, name_y),
                                egui::Align2::LEFT_CENTER,
                                label,
                                crate::theme::semibold(text::BODY),
                                p.text,
                            );
                            if !c.detail.is_empty() {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    c.detail.lines().next().unwrap_or_default().to_owned(),
                                    crate::theme::regular(text::CAPTION),
                                    p.text_secondary,
                                );
                                job.wrap =
                                    egui::text::TextWrapping::truncate_at_width(width - 56.0);
                                let g = ui.painter().layout_job(job);
                                ui.painter().galley(
                                    egui::pos2(x, rect.center().y + 2.0),
                                    g,
                                    p.text_secondary,
                                );
                            }
                            if r.clicked() {
                                clicked = Some(i);
                            }
                        }
                    });
                crate::components::scroll::finger_scroll(ui, &scrolled);
            });
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::AdminEvent;
    use zalor_model::group_admin::GroupSettings;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, GroupMembers, Profile, UserId,
    };

    #[test]
    fn triggers() {
        let t = trigger("hi @ngu", 7, &[], true).unwrap();
        assert_eq!(t.kind, TriggerKind::Mention);
        assert_eq!(t.range, 3..7);
        assert_eq!(t.query, "ngu");
        assert_eq!(
            trigger("hi @Nguyễn Văn", 14, &[], true).unwrap().query,
            "Nguyễn Văn"
        );
        assert!(
            trigger("mail a@b", 8, &[], true).is_none(),
            "needs a space before @"
        );
        assert!(
            trigger("hi @an", 6, &[], false).is_none(),
            "1-1 chats have no mentions"
        );
        assert!(trigger("@a\nb", 4, &[], true).is_none());
        let q = trigger("/chao", 5, &[], false).unwrap();
        assert_eq!((q.kind, q.query.as_str()), (TriggerKind::Quick, "chao"));
        assert!(trigger("/-heart", 7, &[], false).is_none());
        assert!(trigger("a /b c", 6, &[], false).is_none());
        // Inside an existing mention token: nothing.
        let m = MentionSpan {
            range: 0..3,
            uid: "1".into(),
            kind: MentionKind::User,
        };
        assert!(trigger("@An", 3, &[m], true).is_none());
    }

    fn group_state(members: usize, me_admin: bool) -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("g:1");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group {
                member_count: members as u32,
            },
            "Nhóm",
        )]));
        let names = ["Nguyễn Văn Ánh", "Trần Bình", "Lê Anh"];
        let mut ids: Vec<UserId> = (0..members).map(|i| UserId::new(format!("u{i}"))).collect();
        ids.push(UserId::new("me"));
        s.apply(ClientEvent::GroupMembersLoaded {
            conv: conv.clone(),
            members: GroupMembers {
                members: ids,
                admins: if me_admin {
                    vec![UserId::new("me")]
                } else {
                    vec![]
                },
                owner: Some(UserId::new("u0")),
            },
            profiles: (0..members.min(3))
                .map(|i| Profile {
                    user_id: UserId::new(format!("u{i}")),
                    display_name: names[i].into(),
                    avatar_url: None,
                })
                .collect(),
        });
        (s, conv)
    }

    #[test]
    fn candidates_filter_fold_and_offer_all() {
        let (s, conv) = group_state(3, false);
        let all = mention_candidates(&s, &conv, "");
        assert_eq!(all[0].kind, MentionKind::All);
        assert_eq!(all.len(), 4, "me is not offered");
        let an: Vec<String> = mention_candidates(&s, &conv, "an")
            .into_iter()
            .map(|c| c.name)
            .collect();
        // "Lê Anh" and "Nguyễn Văn Ánh" have a word starting with "an"; "Trần Bình" contains it.
        assert_eq!(an, ["Lê Anh", "Nguyễn Văn Ánh", "Trần Bình"]);
        assert_eq!(mention_candidates(&s, &conv, "al")[0].name, "All");
        let (big, conv) = group_state(150, false);
        assert!(!may_mention_all(&big, &conv));
        let (big_admin, conv) = group_state(150, true);
        assert!(may_mention_all(&big_admin, &conv));
    }

    #[test]
    fn communities_and_hidden_member_lists_limit_mentions() {
        let (mut s, conv) = group_state(3, false);
        s.apply(ClientEvent::GroupAdmin(AdminEvent::Community {
            conv: conv.clone(),
            community: true,
        }));
        assert!(!may_mention_all(&s, &conv), "no @All in a community");
        s.apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
            conv: conv.clone(),
            settings: GroupSettings {
                lock_view_member: true,
                ..GroupSettings::default()
            },
        }));
        let ids: Vec<String> = mention_candidates(&s, &conv, "")
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["u0"], "only the owner and deputies");
    }

    #[test]
    fn a_quick_message_takes_the_persons_name() {
        let mut state = State::new();
        state.apply(zalor_model::ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                ConvId::new("u:2"),
                zalor_model::ConversationKind::Direct {
                    peer: zalor_model::UserId::new("2"),
                },
                "Bình",
            ),
        ]));
        let conv = ConvId::new("u:2");
        let filled = fill_placeholders(&state, &conv, "Chào {name}! {me} {x}", 0).text;
        assert_eq!(filled, "Chào Bình! {me} {x}");
        let none = fill_placeholders(&state, &ConvId::new("g:1"), "{name}", 0).text;
        assert_eq!(none, "{name}");
    }
}
