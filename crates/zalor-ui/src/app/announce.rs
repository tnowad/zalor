//! What a screen reader is told without being asked: a new message (who from, never what) and
//! an error. Said through two live regions no one sees.

use egui::accesskit::Live;
use egui::{Id, Rect, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};

use crate::i18n::tf;
use crate::model::ModelCore;
use crate::mute::MuteList;
use crate::rail::Section;
use zalor_model::{ConvId, Message, MessageBody, Timestamp};

/// New messages are spoken of this far apart at least: a busy group must not talk without end.
const GAP_MS: i64 = 10_000;
/// In the chat on screen they are read out, so closer together.
const OPEN_GAP_MS: i64 = 3_000;

/// The chat on screen, as it was last looked at.
struct Open {
    conv: ConvId,
    /// The newest message's row id.
    newest: u64,
    /// The time of the newest message of another that has been in the window. What is older
    /// is history being read, not news.
    latest: Timestamp,
    /// The message whose words are being said: its row id and what it was.
    words: Option<(u64, MessageBody)>,
    /// New ones not said yet.
    waiting: u64,
    said_ms: Option<i64>,
}

#[derive(Default)]
pub(crate) struct Announcer {
    /// [`ModelCore::arrivals`] as last looked at; `None` before the first look, which says
    /// nothing.
    seen: Option<u64>,
    /// The chat of a new message not spoken of yet.
    waiting: Option<ConvId>,
    /// When the last one was, and of which chat.
    said: Option<(i64, ConvId)>,
    message: String,
    /// Which of the two regions holds `message`: the same sentence twice in a row is two
    /// messages, and a region that does not change says nothing.
    second: bool,
    error: String,
    open: Option<Open>,
    /// The chat on screen is read further up: its new messages are not in view.
    pub scrolled_up: bool,
}

impl Announcer {
    /// What changed since the last pass. Returns the milliseconds until a new message that
    /// was held back is due.
    fn look(
        &mut self,
        core: &ModelCore,
        mutes: &MuteList,
        on_screen: Option<&ConvId>,
        now_ms: i64,
    ) -> Option<i64> {
        // Neither a hidden chat nor a muted one speaks up.
        let speaks =
            |conv: &ConvId| !core.state().is_hidden(conv) && !mutes.is_muted(conv.as_str(), now_ms);
        let (count, last) = core.arrivals();
        if self.seen.replace(count).is_some_and(|seen| seen != count)
            && let Some(conv) = last
            && speaks(conv)
            // The chat on screen reads its own messages out.
            && on_screen != Some(conv)
        {
            self.waiting = Some(conv.clone());
        }
        // Opened meanwhile: there to be read.
        if on_screen.is_some() && self.waiting.as_ref() == on_screen {
            self.waiting = None;
        }
        // A chat hidden since is not named any longer.
        if self
            .said
            .as_ref()
            .is_some_and(|(_, c)| core.state().is_hidden(c))
        {
            self.message.clear();
        }
        let due = self.said.as_ref().map_or(0, |(at, _)| at + GAP_MS - now_ms);
        if due <= 0
            && let Some(conv) = self.waiting.take()
            && speaks(&conv)
            && let Some(c) = core.state().conversation(&conv)
        {
            // The count makes two in a row from one chat two different things to say.
            let name = crate::describe::name(&c.name);
            let count = c.unread.max(1).to_string();
            self.say(tf(
                "a11y.new_message",
                &[("name", &name), ("count", &count)],
            ));
            if let Some(open) = &mut self.open {
                open.words = None;
            }
            self.said = Some((now_ms, conv));
        }
        match core.state().last_error() {
            // As the banner words it.
            Some(error) => self.error = crate::system_line::message(error),
            None => self.error.clear(),
        }
        let open_due = self.look_open(core, on_screen.filter(|c| speaks(c)), now_ms);
        let due = self.waiting.is_some().then_some(due.max(0));
        [due, open_due].into_iter().flatten().min()
    }

    fn say(&mut self, message: String) {
        self.message = message;
        self.second = !self.second;
    }

    /// New messages of the chat on screen: the first at once, what follows soon after in one
    /// go. Its words are said only while they can be seen.
    fn look_open(&mut self, core: &ModelCore, conv: Option<&ConvId>, now_ms: i64) -> Option<i64> {
        let newest = conv.and_then(|c| {
            let window = core.state().messages(c)?;
            Some((c, window.iter().next_back()?.uid, window))
        });
        let Some((conv, newest, window)) = newest else {
            // Gone from the screen, so gone from the tree.
            if self.open.take().is_some_and(|o| o.said_ms.is_some()) {
                self.message.clear();
            }
            return None;
        };
        let new = |m: &&Message| !m.outgoing && !m.body.is_notice();
        if self.open.as_ref().is_none_or(|o| o.conv != *conv) {
            // Opening a chat says nothing: what is there is there to be read.
            if self.open.is_some() {
                self.message.clear();
            }
            let latest = window.iter().rev().find(new).map_or(Timestamp(0), |m| m.ts);
            self.open = Some(Open {
                conv: conv.clone(),
                newest,
                latest,
                words: None,
                waiting: 0,
                said_ms: None,
            });
            return None;
        }
        let open = self.open.as_mut()?;
        // Recalled, deleted or gone with its time since: its words go too.
        if let Some((uid, body)) = &open.words
            && window.by_uid(*uid).is_none_or(|m| m.body != *body)
        {
            open.words = None;
            self.message.clear();
        }
        if open.newest != newest {
            // Older pages, and a jump back and forth, bring nothing newer than what was seen.
            let after = window.iter().rev().take_while(|m| m.ts > open.latest);
            let mut latest = open.latest;
            for m in after.filter(new) {
                open.waiting += 1;
                latest = latest.max(m.ts);
            }
            open.latest = latest;
            open.newest = newest;
        }
        if open.waiting == 0 {
            return None;
        }
        let due = open.said_ms.map_or(0, |at| at + OPEN_GAP_MS - now_ms);
        if due > 0 {
            return Some(due);
        }
        let waiting = std::mem::take(&mut open.waiting);
        // Below what is in view: said to be there, and not read out.
        if self.scrolled_up {
            open.words = None;
            open.said_ms = Some(now_ms);
            self.say(crate::i18n::t("a11y.new_below").to_owned());
            return None;
        }
        if let Some(last) = window.iter().rev().find(new) {
            let name = crate::describe::name(core.state().display_name(&last.sender));
            let text = crate::describe::body(&last.body);
            let message = if waiting > 1 {
                let count = waiting.to_string();
                let args = [("count", &*count), ("name", &*name), ("text", &*text)];
                tf("a11y.open_messages", &args)
            } else {
                tf("a11y.open_message", &[("name", &name), ("text", &text)])
            };
            open.words = Some((last.uid, last.body.clone()));
            open.said_ms = Some(now_ms);
            self.say(message);
        }
        None
    }

    /// `on_screen` is the chat whose messages can be seen right now.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        core: &ModelCore,
        mutes: &MuteList,
        on_screen: Option<&ConvId>,
        now_ms: i64,
    ) {
        if let Some(wait) = self.look(core, mutes, on_screen, now_ms) {
            let wait = u64::try_from(wait).unwrap_or(0);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(wait));
        }
        // Not parts of the window's content: they speak also while that is covered.
        let mut apart = ui.new_child(
            UiBuilder::new()
                .id_salt("zalor-say")
                .accessibility_parent(egui::accesskit_root_id()),
        );
        let message = if self.second {
            "zalor-say-message-2"
        } else {
            "zalor-say-message"
        };
        region(&mut apart, message, Live::Polite, &self.message);
        region(&mut apart, "zalor-say-error", Live::Assertive, &self.error);
    }

    /// Forgets what was said (the app locked, the account changed).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl crate::app::UiApp {
    /// The chat whose messages can be seen: none with a dialog, a viewer or a call over it,
    /// and none while another page is up.
    pub(super) fn chat_on_screen(&self, ctx: &egui::Context, core: &ModelCore) -> Option<ConvId> {
        let messages = matches!(
            self.section,
            Section::Messages | Section::Starred | Section::Todo
        );
        let covered = self.dialog.is_some()
            || self.info_drawer
            || !crate::modal::drawn(ctx).is_empty()
            || viewer_open(ctx)
            || self.video.takes_window(core.state().call());
        (messages && !covered)
            .then(|| core.state().active().cloned())
            .flatten()
    }
}

/// The picture or video viewer is over the window.
fn viewer_open(ctx: &egui::Context) -> bool {
    let open = crate::image_viewer::is_open(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    let open = open || crate::video_viewer::is_open();
    open
}

/// A screen reader, and any other program that reads the tree, gets only what can be seen: the
/// window's content leaves the tree while a viewer, or a page as large as the window, is over
/// it. `root` is the node of the content.
pub(super) fn hide_covered(ctx: &egui::Context, root: Id) {
    let window = ctx.content_rect();
    let page_over = ctx.memory(|m| {
        let top = m.top_modal_layer()?;
        m.area_rect(top.id)
    });
    let page_over = page_over.is_some_and(|r| r.expand(1.0).contains_rect(window));
    if viewer_open(ctx) || page_over {
        ctx.accesskit_node_builder(root, egui::accesskit::Node::set_hidden);
    }
}

fn region(ui: &mut Ui, id: &str, live: Live, text: &str) {
    if text.is_empty() {
        return;
    }
    let id = Id::unique(id);
    // One point in the corner: in the tree, on nobody's way.
    let at = Rect::from_min_size(pos2(0.0, 0.0), vec2(1.0, 1.0));
    let response = ui.interact(at, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_live(live));
}

#[cfg(test)]
mod tests {
    use zalor_model::{ClientEvent, ListEvent, MessageBody, MsgId, Timestamp, UserId};

    use super::*;
    use crate::i18n::{Lang, with_lang};
    use crate::ui_tests::perf_tests::{big_conv, model_with};

    #[test]
    fn a_new_message_names_the_chat_and_never_its_words() {
        let (model, _commands) = model_with(3);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        core.state_mut().close_conversation();
        let mut announcer = Announcer::default();
        let mutes = MuteList::default();
        announcer.look(&core, &mutes, None, 0);
        assert!(announcer.message.is_empty(), "nothing on the first look");
        let arrive = |core: &mut ModelCore, n: i64| {
            core.apply(ClientEvent::MessageReceived {
                conv: big_conv(),
                message: zalor_model::IncomingMessage {
                    server_id: MsgId::new(format!("new{n}")),
                    local_id: None,
                    sender: UserId::new("u1"),
                    ts: Timestamp(1_800_000_000_000 + n),
                    body: MessageBody::Text("mật khẩu là 1234".into()),
                    reactions: zalor_model::Reactions::default(),
                },
            });
        };
        arrive(&mut core, 1);
        with_lang(Lang::En, || announcer.look(&core, &mutes, None, 0));
        assert!(
            announcer.message.contains("Cuộc trò chuyện 0"),
            "{}",
            announcer.message
        );
        assert!(!announcer.message.contains("1234"));
        // A hidden chat says nothing.
        core.apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
        announcer.clear();
        announcer.look(&core, &mutes, None, 0);
        arrive(&mut core, 2);
        announcer.look(&core, &mutes, None, 0);
        assert!(announcer.message.is_empty());
    }

    #[test]
    fn a_busy_chat_is_spoken_of_at_most_every_ten_seconds() {
        let (model, _commands) = model_with(3);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        core.state_mut().close_conversation();
        let mut announcer = Announcer::default();
        let mutes = MuteList::default();
        announcer.look(&core, &mutes, None, 0);
        let mut said = Vec::new();
        for n in 0..50 {
            core.apply(ClientEvent::MessageReceived {
                conv: big_conv(),
                message: zalor_model::IncomingMessage {
                    server_id: MsgId::new(format!("new{n}")),
                    local_id: None,
                    sender: UserId::new("u1"),
                    ts: Timestamp(1_800_000_000_000 + n),
                    body: MessageBody::Text("a".into()),
                    reactions: zalor_model::Reactions::default(),
                },
            });
            announcer.look(&core, &mutes, None, n * 100);
            if said.last() != Some(&announcer.message) {
                said.push(announcer.message.clone());
            }
        }
        assert_eq!(said.len(), 1, "{said:?}");
        // What was held back is said when its time comes, without another message.
        assert_eq!(announcer.look(&core, &mutes, None, 4_900), Some(5_100));
        assert_eq!(announcer.look(&core, &mutes, None, 10_000), None);
        assert_ne!(announcer.message, said[0]);
    }

    fn text(core: &mut ModelCore, n: i64, words: &str) {
        core.apply(ClientEvent::MessageReceived {
            conv: big_conv(),
            message: zalor_model::IncomingMessage {
                server_id: MsgId::new(format!("open{n}")),
                local_id: None,
                sender: UserId::new("u1"),
                ts: Timestamp(1_800_000_000_000 + n),
                body: MessageBody::Text(words.into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
    }

    #[test]
    fn the_chat_on_screen_reads_new_messages_without_a_flood() {
        let (model, _commands) = model_with(20);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let conv = big_conv();
        let on = Some(&conv);
        let mutes = MuteList::default();
        let mut announcer = Announcer::default();
        with_lang(Lang::En, || {
            announcer.look(&core, &mutes, on, 0);
            assert!(announcer.message.is_empty(), "opening a chat says nothing");
            text(&mut core, 1, "xin chào");
            announcer.look(&core, &mutes, on, 100);
            assert!(
                announcer.message.contains("xin chào"),
                "{}",
                announcer.message
            );
            let first = announcer.message.clone();
            for n in 2..30 {
                text(&mut core, n, "nữa");
                announcer.look(&core, &mutes, on, 100 + n);
            }
            assert_eq!(announcer.message, first, "held back");
            assert_eq!(announcer.look(&core, &mutes, on, 3_100), None);
            assert!(announcer.message.contains("28"), "{}", announcer.message);
            // Off the screen (another chat, a dialog, another page), off the tree.
            announcer.look(&core, &mutes, None, 3_200);
            assert!(announcer.message.is_empty());
        });
    }

    #[test]
    fn a_hidden_or_muted_chat_on_screen_stays_silent() {
        let (model, _commands) = model_with(20);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let conv = big_conv();
        let on = Some(&conv);
        let mut muted = MuteList::default();
        muted.mute(conv.as_str(), crate::mute::FOREVER);
        let mut announcer = Announcer::default();
        announcer.look(&core, &muted, on, 0);
        text(&mut core, 1, "bí mật");
        announcer.look(&core, &muted, on, 100);
        assert!(announcer.message.is_empty());
        let none = MuteList::default();
        announcer.look(&core, &none, on, 200);
        text(&mut core, 2, "bí mật");
        announcer.look(&core, &none, on, 300);
        assert!(announcer.message.contains("bí mật"));
        core.apply(ClientEvent::List(ListEvent::HiddenSet(vec![conv.clone()])));
        announcer.look(&core, &none, on, 400);
        assert!(announcer.message.is_empty(), "{}", announcer.message);
    }

    /// The region keeps no words the screen no longer shows, and says nothing about history
    /// that is only being read.
    #[test]
    fn recalled_words_go_and_old_messages_are_not_news() {
        let (model, _commands) = model_with(20);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let conv = big_conv();
        let on = Some(&conv);
        let mutes = MuteList::default();
        let mut announcer = Announcer::default();
        with_lang(Lang::En, || {
            announcer.look(&core, &mutes, on, 0);
            text(&mut core, 1, "số thẻ");
            announcer.look(&core, &mutes, on, 100);
            assert!(announcer.message.contains("số thẻ"));
            core.apply(ClientEvent::MessageRecalled {
                conv: conv.clone(),
                msg: MsgId::new("open1"),
            });
            announcer.look(&core, &mutes, on, 200);
            assert!(announcer.message.is_empty(), "{}", announcer.message);
            // The newest goes, so an older one is newest again, then it is followed by one of
            // a time already heard of: what a jump back and forth looks like.
            core.apply(ClientEvent::MessageRecalled {
                conv: conv.clone(),
                msg: MsgId::new("open1"),
            });
            text(&mut core, 0, "cũ");
            announcer.look(&core, &mutes, on, 4_000);
            assert!(announcer.message.is_empty(), "{}", announcer.message);
        });
    }

    /// Read further up, the new message is not on screen: said to be there, not read out.
    #[test]
    fn scrolled_up_a_new_message_is_not_read_out() {
        let (model, _commands) = model_with(20);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let conv = big_conv();
        let on = Some(&conv);
        let mutes = MuteList::default();
        let mut announcer = Announcer::default();
        with_lang(Lang::En, || {
            announcer.look(&core, &mutes, on, 0);
            announcer.scrolled_up = true;
            text(&mut core, 1, "số thẻ");
            announcer.look(&core, &mutes, on, 100);
            assert_eq!(announcer.message, "New message below");
        });
    }

    #[test]
    fn the_same_words_twice_are_said_twice() {
        let (model, _commands) = model_with(20);
        let mut core = model.lock();
        core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let conv = big_conv();
        let on = Some(&conv);
        let mutes = MuteList::default();
        let mut announcer = Announcer::default();
        announcer.look(&core, &mutes, on, 0);
        text(&mut core, 1, "ok");
        announcer.look(&core, &mutes, on, 100);
        let first = (announcer.message.clone(), announcer.second);
        text(&mut core, 2, "ok");
        announcer.look(&core, &mutes, on, 4_000);
        assert_eq!(announcer.message, first.0);
        assert_ne!(announcer.second, first.1, "in the other region");
    }
}
