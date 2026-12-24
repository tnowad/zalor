//! What a screen reader is told without being asked: a new message (who from, never what) and
//! an error. Said through two live regions no one sees.

use egui::accesskit::Live;
use egui::{Id, Rect, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::i18n::tf;
use crate::model::ModelCore;
use crate::mute::MuteList;
use crate::rail::Section;
use zalor_model::ConvId;

/// New messages are spoken of this far apart at least: a busy group must not talk without end.
const GAP_MS: i64 = 10_000;
/// In the chat on screen they are read out, so closer together.
const OPEN_GAP_MS: i64 = 3_000;

/// The chat on screen, as it was last looked at.
struct Open {
    conv: ConvId,
    /// The newest message's row id.
    newest: u64,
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
    error: String,
    open: Option<Open>,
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
            self.message = tf(
                "a11y.new_message",
                &[("name", &c.name), ("count", &c.unread.max(1).to_string())],
            );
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
        if self.open.as_ref().is_none_or(|o| o.conv != *conv) {
            // Opening a chat says nothing: what is there is there to be read.
            if self.open.is_some() {
                self.message.clear();
            }
            self.open = Some(Open {
                conv: conv.clone(),
                newest,
                waiting: 0,
                said_ms: None,
            });
            return None;
        }
        let open = self.open.as_mut()?;
        let new = |m: &&zalor_model::Message| !m.outgoing && !m.body.is_notice();
        if open.newest != newest {
            let after = window.iter().rev().take_while(|m| m.uid != open.newest);
            let count = after.filter(new).count();
            // A window that was replaced (a jump to older messages) has nothing new in it.
            if window.by_uid(open.newest).is_some() {
                open.waiting += count as u64;
            }
            open.newest = newest;
        }
        if open.waiting == 0 {
            return None;
        }
        let due = open.said_ms.map_or(0, |at| at + OPEN_GAP_MS - now_ms);
        if due > 0 {
            return Some(due);
        }
        if let Some(last) = window.iter().rev().find(new) {
            let name = core.state().display_name(&last.sender);
            let text = crate::describe::body(&last.body);
            self.message = if open.waiting > 1 {
                let count = open.waiting.to_string();
                let args = [("count", &*count), ("name", name), ("text", &text)];
                tf("a11y.open_messages", &args)
            } else {
                tf("a11y.open_message", &[("name", name), ("text", &text)])
            };
            open.said_ms = Some(now_ms);
        }
        open.waiting = 0;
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
        region(ui, "zalor-say-message", Live::Polite, &self.message);
        region(ui, "zalor-say-error", Live::Assertive, &self.error);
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
            || !crate::modal::drawn(ctx).is_empty()
            || crate::image_viewer::is_open(ctx)
            || self.video.takes_window(core.state().call());
        #[cfg(not(target_arch = "wasm32"))]
        let covered = covered || crate::video_viewer::is_open();
        (messages && !covered)
            .then(|| core.state().active().cloned())
            .flatten()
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
}
