//! The chat list: listing, opening and reading conversations, and keeping it in order.

use super::{HISTORY_PAGE, State};
use crate::domain::{
    ChatTab, Conversation, ConversationKind, ListEntry, Message, Preview, Profile, SpecialChat,
    TopMember,
};
use crate::event::Command;
use crate::group_create::NewGroup;
use crate::ids::{ConvId, UserId};
use crate::window::MessageWindow;

fn is_official(c: &Conversation) -> bool {
    matches!(c.special, SpecialChat::Official { .. })
}

impl State {
    /// The chat list of `tab`, in order: pinned first (highest pin first), then by last
    /// activity, newest first. The unpinned stranger conversations of the tab are folded into
    /// one [`ListEntry::Strangers`] line where the newest of them would be, and the unpinned
    /// Official Accounts into one [`ListEntry::MediaBox`] line (unless that is switched off).
    pub fn chat_list(&self, tab: ChatTab) -> Vec<ListEntry<'_>> {
        self.chat_list_folding(tab, !self.organizer.media_box_off)
    }

    /// [`Self::chat_list`], with the Official Accounts as ordinary rows unless `media_box`
    /// (a filtered list shows the ones that pass the filter).
    pub fn chat_list_folding(&self, tab: ChatTab, media_box: bool) -> Vec<ListEntry<'_>> {
        let media_box = media_box && !self.organizer.media_box_off;
        // As a tab of its own the Media Box is not listed under "Focused" or "Other" at all.
        let boxed = self.arrangement.media_box_tab && !self.organizer.media_box_off;
        let mut out = Vec::new();
        let (mut strangers, mut official): (Option<usize>, Option<usize>) = (None, None);
        for c in self
            .conversations()
            .filter(|c| self.in_tab(c, tab) && !self.is_hidden(&c.id) && !self.is_set_aside(&c.id))
        {
            if boxed && !c.is_pinned() && is_official(c) {
                continue;
            }
            let (slot, line) = if c.is_pinned() {
                out.push(ListEntry::Conversation(c));
                continue;
            } else if media_box && is_official(c) {
                let line = ListEntry::MediaBox {
                    count: 0,
                    unread: 0,
                    newest: c,
                };
                (&mut official, line)
            } else if c.stranger && !is_official(c) {
                let line = ListEntry::Strangers {
                    count: 0,
                    unread: 0,
                    newest: c,
                };
                (&mut strangers, line)
            } else {
                out.push(ListEntry::Conversation(c));
                continue;
            };
            let at = *slot.get_or_insert_with(|| {
                out.push(line);
                out.len() - 1
            });
            if let ListEntry::Strangers { count, unread, .. }
            | ListEntry::MediaBox { count, unread, .. } = &mut out[at]
            {
                *count += 1;
                *unread += c.unread;
            }
        }
        if self.organizer.media_box_pinned
            && let Some(at) = official
        {
            let line = out.remove(at);
            out.insert(0, line);
        }
        out
    }

    /// The unpinned stranger conversations of `tab` (behind its [`ListEntry::Strangers`]
    /// line), newest first.
    pub fn strangers(&self, tab: ChatTab) -> impl Iterator<Item = &Conversation> {
        self.folded(tab).filter(|c| c.stranger && !is_official(c))
    }

    /// The conversations behind the [`ListEntry::MediaBox`] line of `tab`, newest first.
    pub fn media_box(&self, tab: ChatTab) -> impl Iterator<Item = &Conversation> {
        let on = !self.organizer.media_box_off;
        self.folded(tab).filter(move |c| on && is_official(c))
    }

    fn folded(&self, tab: ChatTab) -> impl Iterator<Item = &Conversation> {
        self.conversations()
            .filter(move |c| self.in_tab(c, tab) && !c.is_pinned() && !self.is_hidden(&c.id))
            .filter(|c| !self.is_set_aside(&c.id))
    }

    /// Whether `c` is listed under `tab`. With the tabs switched off, "Focused" is the whole
    /// list and "Other" is empty.
    pub(super) fn in_tab(&self, c: &Conversation, tab: ChatTab) -> bool {
        if self.privacy.separate_tabs() {
            c.tab == tab
        } else {
            tab == ChatTab::Focused
        }
    }

    /// Conversations of `tab` with something unread (for the tab's dot).
    pub fn unread_in(&self, tab: ChatTab) -> usize {
        // With the Media Box a tab of its own, its chats are counted there and nowhere else.
        let boxed = self.arrangement.media_box_tab && !self.organizer.media_box_off;
        self.conversations
            .values()
            .filter(|c| self.in_tab(c, tab) && c.has_unread() && self.counts_unread(&c.id))
            .filter(|c| !(boxed && !c.is_pinned() && is_official(c)))
            .count()
    }

    /// The unread count of the chats that may be shown: a hidden one in it would tell of itself.
    pub fn total_unread(&self) -> u32 {
        self.conversations
            .values()
            .filter(|c| self.counts_unread(&c.id))
            .map(|c| c.unread)
            .fold(0, u32::saturating_add)
    }

    /// The conversations with unread messages (or marked unread), sorted by id.
    pub fn unread_conversations(&self) -> std::sync::Arc<[ConvId]> {
        let mut convs: Vec<ConvId> = self
            .conversations
            .values()
            .filter(|c| c.has_unread())
            .map(|c| c.id.clone())
            .collect();
        convs.sort();
        convs.into()
    }

    /// Marks `conv` read without opening it (a notification's "Mark as read"): clears its unread
    /// count and mention marker and returns the read receipt for the newest loaded message.
    pub fn mark_conversation_read(&mut self, conv: &ConvId) -> Vec<Command> {
        let Some(c) = self.conversations.get_mut(conv) else {
            return Vec::new();
        };
        if !c.has_unread() {
            return Vec::new();
        }
        c.unread = 0;
        c.marked_unread = false;
        c.rev += 1;
        self.list.mentions.remove(conv);
        self.busy.remove(conv);
        self.mark_changed();
        self.windows
            .get(conv)
            .and_then(MessageWindow::newest_server_id)
            .map(|up_to| Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            })
            .into_iter()
            .collect()
    }

    /// Asks the client to create `group`, or says why it cannot be created.
    pub fn create_group(&mut self, group: NewGroup) -> Result<Command, &'static str> {
        match group.problem() {
            Some(problem) => Err(problem),
            None => Ok(Command::CreateGroup(group)),
        }
    }

    /// Opens `conv` and asks for its history. Its unread count and notices are cleared, and a
    /// read receipt asked for, only if it is being read (`State::reading`); otherwise that is
    /// left to [`State::set_attended`], when somebody looks.
    pub fn open_conversation(&mut self, conv: &ConvId) -> Vec<Command> {
        let mut commands = Vec::new();
        // Used up even when nothing opens: a pass must not wait for the chat to come back.
        let passed = self.list.pin_passed.take().as_ref() == Some(conv);
        // Its history could be that of a hidden chat.
        if self.hidden_withheld()
            || !self.conversations.contains_key(conv)
            || self.hold_for_pin(conv, passed)
        {
            return commands;
        }
        self.see_woken(conv);
        let Some(c) = self.conversations.get_mut(conv) else {
            return commands;
        };
        self.opened_lately.insert(conv.clone());
        let left = self
            .active
            .replace(conv.clone())
            .filter(|left| left != conv);
        let unread_now = c.unread;
        let had_unread = unread_now > 0;
        // Behind the lock or in a window nobody looks at, being open is not being read.
        let reading = !self.away || self.surfaces.watches(conv);
        self.opened_unseen = (!reading).then(|| conv.clone());
        let mut read = reading && self.list.mentions.remove(conv);
        if reading && c.has_unread() {
            c.unread = 0;
            c.marked_unread = false;
            c.rev += 1;
            read = true;
        }
        if reading && self.notices.read_conv(conv) {
            read = true;
        }
        if read {
            self.mark_changed();
        }
        if had_unread {
            self.note_unread_on_open(conv, unread_now);
        } else if self.unread_marks.keys().any(|k| k != conv) {
            self.unread_marks.clear();
        }
        if let Some(left) = left {
            self.shrink_window(&left);
        }
        commands.extend(self.read_back_trimmed(conv));
        let window = self.windows.entry(conv.clone()).or_default();
        if !window.requested {
            window.requested = true;
            window.loading_older = true;
            commands.push(Command::LoadHistory {
                conv: conv.clone(),
                before: None,
                limit: HISTORY_PAGE,
            });
        } else if reading
            && had_unread
            && let Some(up_to) = window.newest_server_id()
        {
            commands.push(Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            });
        }
        commands.extend(self.request_pins(conv));
        commands
    }

    /// What a surface beside the main window needs of `conv`: its history, without opening it
    /// there, so that nothing counts as read and the main window stays as it is. Nothing for a
    /// hidden chat.
    pub fn load_apart(&mut self, conv: &ConvId) -> Vec<Command> {
        if self.is_hidden(conv) || !self.conversations.contains_key(conv) {
            return Vec::new();
        }
        let mut commands: Vec<Command> = self.read_back_trimmed(conv).into_iter().collect();
        let window = self.windows.entry(conv.clone()).or_default();
        if !window.requested {
            window.requested = true;
            window.loading_older = true;
            commands.push(Command::LoadHistory {
                conv: conv.clone(),
                before: None,
                limit: HISTORY_PAGE,
            });
        }
        commands.extend(self.request_pins(conv));
        commands
    }

    pub fn close_conversation(&mut self) {
        self.active = None;
        self.unread_marks.clear();
    }

    /// Makes `conv` the open conversation and returns the one that was, with none of what
    /// [`State::open_conversation`] does: for drawing another window's conversation, which
    /// asks what is open.
    pub fn swap_active(&mut self, conv: Option<ConvId>) -> Option<ConvId> {
        std::mem::replace(&mut self.active, conv)
    }

    /// The window became attended (shown and focused) or stopped being so. Coming back clears the
    /// open conversation's unread count and returns the read receipt for it, if one is due.
    pub fn set_attended(&mut self, attended: bool) -> Vec<Command> {
        let was = !self.away;
        self.away = !attended;
        if was || !attended {
            return Vec::new();
        }
        let Some(conv) = self.active.clone() else {
            return Vec::new();
        };
        let opened = self.opened_unseen.take().as_ref() == Some(&conv);
        let Some(c) = self.conversations.get_mut(&conv) else {
            return Vec::new();
        };
        if c.unread == 0 && !(opened && c.has_unread()) {
            return Vec::new();
        }
        c.unread = 0;
        // A mark set by hand on the chat that was already open stays.
        if opened {
            c.marked_unread = false;
        }
        c.rev += 1;
        self.list.mentions.remove(&conv);
        self.notices.read_conv(&conv);
        self.mark_changed();
        self.windows
            .get(&conv)
            .and_then(MessageWindow::newest_server_id)
            .map(|up_to| Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            })
            .into_iter()
            .collect()
    }

    pub(super) fn discover_conversations(&mut self, list: Vec<Conversation>) {
        let new: Vec<Conversation> = list
            .into_iter()
            .filter(|c| !self.conversations.contains_key(&c.id))
            .collect();
        if !new.is_empty() {
            self.merge_conversations(new);
        }
    }

    pub(super) fn unread_cleared(&mut self, conv: &ConvId) {
        self.busy.remove(conv);
        self.list.mentions.remove(conv);
        if let Some(c) = self.conversations.get_mut(conv)
            && c.has_unread()
        {
            c.unread = 0;
            c.marked_unread = false;
            c.rev += 1;
        }
    }

    pub(super) fn merge_conversations(&mut self, list: Vec<Conversation>) {
        for incoming in list {
            let reading = self.reading(&incoming.id);
            if let Some(existing) = self.conversations.get_mut(&incoming.id) {
                existing.kind = incoming.kind;
                existing.name = incoming.name;
                // A source that knows no picture does not take away a known one.
                if incoming.avatar_url.is_some() {
                    existing.avatar_url = incoming.avatar_url;
                }
                existing.pin_ts = incoming.pin_ts;
                existing.tab = incoming.tab;
                existing.stranger = incoming.stranger;
                existing.special = incoming.special;
                if !incoming.top_members.is_empty() {
                    existing.top_members = incoming.top_members;
                }
                if !reading {
                    // Nothing unread any more (read on another device): no "@" marker either.
                    if incoming.unread == 0 {
                        self.list.mentions.remove(&incoming.id);
                    }
                    existing.unread = incoming.unread;
                    existing.marked_unread = incoming.marked_unread;
                }
                if incoming.last_activity >= existing.last_activity {
                    existing.last_activity = incoming.last_activity;
                    existing.last_message = incoming.last_message;
                }
                existing.rev += 1;
            } else {
                let mut c = incoming;
                c.rev = 1;
                self.conversations.insert(c.id.clone(), c);
            }
        }
        self.reapply_nicknames();
        self.resort();
    }

    /// Records the member avatars of groups ([`ClientEvent::GroupTopMembers`]). Their pictures
    /// are the members' pictures everywhere (message rows included), and a lookup that found
    /// none keeps the one already known.
    pub(super) fn set_top_members(&mut self, groups: Vec<(ConvId, Vec<TopMember>)>) {
        for (id, mut members) in groups {
            for m in &mut members {
                if m.avatar_url.is_none() {
                    m.avatar_url = self.profile(&m.user_id).and_then(|p| p.avatar_url.clone());
                }
                if !m.name.is_empty() {
                    let profile = Profile {
                        user_id: m.user_id.clone(),
                        display_name: m.name.clone(),
                        avatar_url: m.avatar_url.clone(),
                    };
                    self.put_profile(profile, false);
                }
            }
            if let Some(c) = self.conversations.get_mut(&id)
                && c.top_members != members
            {
                c.top_members = members;
                c.rev += 1;
            }
        }
    }

    pub(super) fn insert_placeholder(&mut self, conv: &ConvId, sender: &UserId) {
        // A group's first message (a new group): a group row until the client names it.
        let mut c = if let Some(group) = conv.as_str().strip_prefix("g:") {
            Conversation::new(
                conv.clone(),
                ConversationKind::Group { member_count: 0 },
                group,
            )
        } else {
            let name = self.display_name(sender).to_owned();
            Conversation::new(
                conv.clone(),
                ConversationKind::Direct {
                    peer: sender.clone(),
                },
                name,
            )
        };
        c.rev = 1;
        self.conversations.insert(conv.clone(), c);
        self.reposition(conv);
    }

    /// Moves the conversation's preview forward if `message` is its newest.
    pub(super) fn touch_preview(&mut self, conv: &ConvId, message: &Message) {
        let Some(c) = self.conversations.get_mut(conv) else {
            return;
        };
        if message.ts < c.last_activity {
            return;
        }
        // The order stays as it is when neither the time nor whether the chat is listed changes
        // (a restored chat's newest message, a send's echo).
        let moved = message.ts != c.last_activity || c.last_message.is_none();
        c.last_activity = message.ts;
        c.last_message = Some(Preview {
            sender: message.sender.clone(),
            text: message.body.preview_text(),
            ts: message.ts,
        });
        c.rev += 1;
        if moved {
            self.reposition(conv);
        }
    }
}

#[cfg(test)]
mod order_tests {
    use super::State;
    use crate::domain::{Account, Conversation, ConversationKind, IncomingMessage, MessageBody};
    use crate::event::ClientEvent;
    use crate::ids::{ConvId, MsgId, Timestamp, UserId};

    fn order(s: &State) -> Vec<&str> {
        s.conversations().map(|c| c.id.as_str()).collect()
    }

    fn receive(s: &mut State, conv: &str, ts: i64) {
        s.apply(ClientEvent::MessageReceived {
            conv: ConvId::new(conv),
            message: IncomingMessage {
                server_id: MsgId::new(format!("{conv}-{ts}")),
                local_id: None,
                sender: UserId::new("an"),
                ts: Timestamp(ts),
                body: MessageBody::Text("hi".into()),
                reactions: crate::reactions::Reactions::default(),
            },
        });
    }

    /// The order is kept in place: a chat that moves, one that gets its first message at the
    /// time it already had, and one that becomes listed by it.
    #[test]
    fn the_order_follows_the_messages() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(
            [("a", 30), ("b", 20), ("c", 10)]
                .map(|(id, ts)| {
                    let kind = ConversationKind::Direct {
                        peer: UserId::new(id),
                    };
                    let mut c = Conversation::new(ConvId::new(id), kind, id);
                    c.last_activity = Timestamp(ts);
                    c
                })
                .to_vec(),
        ));
        assert_eq!(order(&s), ["a", "b", "c"]);
        receive(&mut s, "c", 40);
        assert_eq!(order(&s), ["c", "a", "b"]);
        // A contact opened to write to is not listed until a message is there.
        let (id, _) = s.open_direct(&UserId::new("d"), None, None).unwrap();
        assert_eq!(order(&s), ["c", "a", "b"]);
        receive(&mut s, id.as_str(), 0);
        assert_eq!(order(&s), ["c", "a", "b", id.as_str()]);
    }

    /// A later load that knows no picture keeps the one already known.
    #[test]
    fn a_load_without_a_picture_keeps_the_known_one() {
        let mut s = State::new();
        let kind = ConversationKind::Direct {
            peer: UserId::new("a"),
        };
        let mut c = Conversation::new(ConvId::new("a"), kind, "a");
        c.avatar_url = Some("https://ava.test/a.jpg".into());
        s.apply(ClientEvent::ConversationsLoaded(vec![c.clone()]));
        c.avatar_url = None;
        s.apply(ClientEvent::ConversationsLoaded(vec![c]));
        let kept = s.conversation(&ConvId::new("a")).unwrap();
        assert_eq!(kept.avatar_url.as_deref(), Some("https://ava.test/a.jpg"));
    }
}
