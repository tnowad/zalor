//! Reporting a message of the other person in a 1-1 chat (`docs/re/message-actions.md`
//! section 14).

use super::State;
use crate::domain::{AttachmentKind, ConversationKind, Message, MessageBody};
use crate::event::Command;
use crate::ids::ConvId;
use crate::list_actions::{ListCommand, ReportReason, ReportState, Undo};

/// What a report says about `m` (PC `getContentMessageToReport`): its text, a link, or the
/// address of its picture, video or voice. `None` for a message with none of these.
fn reported_content(body: &MessageBody) -> Option<String> {
    let content = match body {
        MessageBody::Text(t) => t.clone(),
        MessageBody::RichText(r) => r.text.clone(),
        MessageBody::Link(l) if l.title.is_empty() => l.url.clone(),
        MessageBody::Link(l) => l.title.clone(),
        MessageBody::Attachment(a) if a.kind == AttachmentKind::File => a.name.clone(),
        MessageBody::Attachment(a) => a.full_url.clone().or_else(|| a.url.clone())?,
        _ => return None,
    };
    (!content.is_empty()).then_some(content)
}

impl State {
    /// Whether message `m` of `conv` can be reported: a message of the other person of a 1-1
    /// chat that is on the server and has something to show for itself.
    pub fn may_report_message(&self, conv: &ConvId, m: &Message) -> bool {
        !m.outgoing
            && m.server_id.is_some()
            && reported_content(&m.body).is_some()
            && self.conversations.get(conv).is_some_and(
                |c| matches!(&c.kind, ConversationKind::Direct { peer } if *peer == m.sender),
            )
    }

    /// Reports the person of `conv` with their message `uid` attached. "Other" needs a text.
    /// `None` when it cannot be reported or a report is still going out.
    pub fn report_message(
        &mut self,
        conv: &ConvId,
        uid: u64,
        reason: ReportReason,
        text: &str,
    ) -> Option<Command> {
        self.account()?;
        let m = self.windows.get(conv)?.by_uid(uid)?;
        if !self.may_report_message(conv, m) {
            return None;
        }
        let msg = m.server_id.clone()?;
        let quoted = reported_content(&m.body)?;
        let text = text.trim();
        if (reason == ReportReason::Other && text.is_empty())
            || matches!(self.list.report, Some(ReportState::Sending(_)))
        {
            return None;
        }
        let ticket = self.ticket(Undo::Report);
        self.list.report = Some(ReportState::Sending(ticket));
        Some(Command::List(ListCommand::ReportMessage {
            ticket,
            conv: conv.clone(),
            msg,
            quoted,
            reason: reason.code(),
            text: text.to_owned(),
        }))
    }
}
