//! Scrolling to something that is not loaded: a pinned message, or a day. The history on this
//! device is loaded back to it first.

use std::time::Duration;

use egui::Context;
use zalor_model::{ConvId, HistoryTarget, MsgId, State};

use crate::date_jump::{DateChoice, DateJump};
use crate::message_log::MessageLog;

/// What the screen is asked to do.
pub(crate) enum Step {
    Load(HistoryTarget),
    /// The pinned message is not on this device.
    Missing(MsgId),
}

#[derive(Default)]
pub(crate) struct HistoryJump {
    wait: Option<(ConvId, HistoryTarget)>,
    /// The history was asked for the wait: until then an answer is one to an earlier request.
    asked: bool,
    /// The open "Go to date" dialog.
    date: Option<(ConvId, DateJump)>,
}

impl HistoryJump {
    pub fn find_message(&mut self, conv: &ConvId, msg: &MsgId) {
        self.wait = Some((conv.clone(), HistoryTarget::Message(msg.clone())));
        self.asked = false;
    }

    pub fn pick_date(&mut self, conv: &ConvId) {
        self.date = Some((conv.clone(), DateJump::default()));
    }

    /// Shows the date dialog and moves a wait on. `conv` is the open conversation.
    pub fn show(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
        log: &mut MessageLog,
    ) -> Option<Step> {
        self.date.take_if(|(c, _)| c != conv);
        self.wait.take_if(|(c, _)| c != conv);
        if let Some((_, dialog)) = &mut self.date {
            match dialog.show(ctx) {
                Some(DateChoice::Close) => {
                    self.date = None;
                    self.wait = None;
                }
                Some(DateChoice::Go(at)) => {
                    self.wait = Some((conv.clone(), HistoryTarget::Since(at)));
                    self.asked = false;
                }
                None => {}
            }
        }
        let (_, target) = self.wait.as_ref()?;
        let window = state.messages(conv)?;
        let found = state.history_located(conv, target).filter(|_| self.asked);
        match target {
            HistoryTarget::Message(id) => {
                if let Some(m) = window.by_server_id(id) {
                    log.jump_to(m.uid);
                } else if found.is_some() {
                    let id = id.clone();
                    self.wait = None;
                    return Some(Step::Missing(id));
                } else {
                    return self.load(ctx, window.is_loading_older());
                }
            }
            HistoryTarget::Since(at) => {
                // The loaded messages reach back past the day, or there is nothing older.
                let covered = window.iter().next().is_some_and(|m| m.ts <= *at);
                let stored = found
                    .flatten()
                    .and_then(|id| window.by_server_id(id))
                    .map(|m| m.uid);
                let loaded = || {
                    window
                        .iter()
                        .find(|m| m.ts >= *at)
                        .or_else(|| window.iter().last())
                        .map(|m| m.uid)
                };
                let uid = if covered {
                    loaded()
                } else if found.is_none() {
                    return self.load(ctx, window.is_loading_older());
                } else {
                    stored.or_else(|| (!window.has_older()).then(loaded).flatten())
                };
                let Some(uid) = uid else {
                    if let Some((_, dialog)) = &mut self.date {
                        dialog.nothing_found();
                    }
                    self.wait = None;
                    return None;
                };
                log.jump_to(uid);
                self.date = None;
            }
        }
        self.wait = None;
        ctx.request_repaint();
        None
    }

    fn load(&mut self, ctx: &Context, loading: bool) -> Option<Step> {
        ctx.request_repaint_after(Duration::from_millis(100));
        let (_, target) = self.wait.as_ref()?;
        let target = (!loading).then(|| target.clone())?;
        self.asked = true;
        Some(Step::Load(target))
    }
}
