//! Link-preview intents on [`State`] (`crate::link_preview`): the composer reports its text, the
//! card appears when `parselink` answers, and a send with a card becomes a link message.

use super::State;
use crate::compose::Quote;
use crate::domain::MessageBody;
use crate::event::Command;
use crate::ids::{ConvId, Timestamp};
use crate::link_preview::{LinkCommand, LinkEvent, OutLink};
use crate::{LocalId, RichText};

impl State {
    /// The card to show above `conv`'s composer, once `parselink` answered.
    pub fn link_preview(&self, conv: &ConvId) -> Option<&OutLink> {
        self.link_previews.ready(conv)
    }

    /// `conv`'s draft became `text` (`pasted`: by a paste; `has_quote`: a reply is pending).
    /// Returns the `parselink` fetch to start, if the text has a new link.
    pub fn link_text_changed(
        &mut self,
        conv: &ConvId,
        text: &str,
        pasted: bool,
        has_quote: bool,
    ) -> Option<Command> {
        self.account()?;
        if !self.may_look_up(conv) {
            // A card looked up before the chat turned out to be encrypted goes too.
            self.link_previews.take_for_send(conv);
            return None;
        }
        self.link_previews
            .text_changed(conv, text, pasted, has_quote)
            .map(Command::Link)
    }

    /// The card's X: the draft goes out without a preview.
    pub fn close_link_preview(&mut self, conv: &ConvId) {
        self.link_previews.close(conv);
    }

    pub(in crate::state) fn apply_link(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Loaded { conv, url, link } => self.link_previews.loaded(&conv, &url, link),
        }
    }

    /// Sends `text` the way the composer's Enter does ([`Self::send_rich`]), as a link message
    /// when a card is ready (PC `_sendPlainText`). Without styles the whole text rides in the
    /// link message; with styles the link goes with no text and the styled text follows as its
    /// own message (PC sends the text items on their own then). A reply never carries a card.
    pub fn send_with_link(
        &mut self,
        conv: &ConvId,
        text: RichText,
        quote: Option<Quote>,
        now: Timestamp,
    ) -> Vec<Command> {
        let link = if quote.is_none() && !text.text.trim().is_empty() {
            self.link_previews.take_for_send(conv)
        } else {
            None
        };
        let Some(link) = link else {
            return self.send_rich(conv, text, quote, now).into_iter().collect();
        };
        let (carried, rest) = if text.styles.is_empty() {
            (text.sanitized(), None)
        } else {
            (RichText::default(), Some(text))
        };
        let mut out = Vec::new();
        if let Some(command) = self.send_link(conv, carried, link, now) {
            out.push(command);
        }
        if let Some(rest) = rest {
            out.extend(self.send_rich(conv, rest, None, now));
        }
        out
    }

    /// Inserts the pending link message and returns the command that sends it.
    fn send_link(
        &mut self,
        conv: &ConvId,
        text: RichText,
        link: OutLink,
        now: Timestamp,
    ) -> Option<Command> {
        let local_id: LocalId =
            self.insert_pending(conv, MessageBody::Link(link.card(&text.text)), now)?;
        self.link_previews
            .remember_sent(local_id, text.clone(), link.clone());
        Some(Command::Link(LinkCommand::Send {
            conv: conv.clone(),
            local_id,
            text: Box::new(text),
            link: Box::new(link),
        }))
    }
}
