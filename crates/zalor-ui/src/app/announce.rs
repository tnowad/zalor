//! What a screen reader is told without being asked: a new message (who from, never what) and
//! an error. Said through two live regions no one sees.

use egui::accesskit::Live;
use egui::{Id, Rect, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::i18n::tf;
use crate::model::ModelCore;
use crate::mute::MuteList;
use zalor_model::ConvId;

/// New messages are spoken of this far apart at least: a busy group must not talk without end.
const GAP_MS: i64 = 10_000;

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
}

impl Announcer {
    /// What changed since the last pass. Returns the milliseconds until a new message that
    /// was held back is due.
    fn look(&mut self, core: &ModelCore, mutes: &MuteList, now_ms: i64) -> Option<i64> {
        // Neither a hidden chat nor a muted one speaks up.
        let speaks =
            |conv: &ConvId| !core.state().is_hidden(conv) && !mutes.is_muted(conv.as_str(), now_ms);
        let (count, last) = core.arrivals();
        if self.seen.replace(count).is_some_and(|seen| seen != count)
            && let Some(conv) = last
            && speaks(conv)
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
        self.waiting.is_some().then_some(due.max(0))
    }

    pub fn show(&mut self, ui: &mut Ui, core: &ModelCore, mutes: &MuteList, now_ms: i64) {
        if let Some(wait) = self.look(core, mutes, now_ms) {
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
        announcer.look(&core, &mutes, 0);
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
        with_lang(Lang::En, || announcer.look(&core, &mutes, 0));
        assert!(
            announcer.message.contains("Cuộc trò chuyện 0"),
            "{}",
            announcer.message
        );
        assert!(!announcer.message.contains("1234"));
        // A hidden chat says nothing.
        core.apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
        announcer.clear();
        announcer.look(&core, &mutes, 0);
        arrive(&mut core, 2);
        announcer.look(&core, &mutes, 0);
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
        announcer.look(&core, &mutes, 0);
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
            announcer.look(&core, &mutes, n * 100);
            if said.last() != Some(&announcer.message) {
                said.push(announcer.message.clone());
            }
        }
        assert_eq!(said.len(), 1, "{said:?}");
        // What was held back is said when its time comes, without another message.
        assert_eq!(announcer.look(&core, &mutes, 4_900), Some(5_100));
        assert_eq!(announcer.look(&core, &mutes, 10_000), None);
        assert_ne!(announcer.message, said[0]);
    }
}
