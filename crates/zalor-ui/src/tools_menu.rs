//! The rail's Tools menu, after the official "zBusiness Tool" popover (`STR_BUSINESS_TOOL`):
//! quick messages, conversation labels and auto reply. (Starred messages have their own rail tile; broadcast
//! is a business-plan tool and is not offered.)

use egui::{Context, Response};
use zalor_model::Command;

use crate::composer::quick_manager::{Manager, QuickAction};
use crate::composer::{ComposerOutput, Request};
use crate::i18n::t;
use crate::model::ModelCore;

/// A menu entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    QuickMessages,
    Labels,
    AutoReply,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::QuickMessages, Tool::Labels, Tool::AutoReply];

    pub fn label_key(self) -> &'static str {
        match self {
            Tool::QuickMessages => "tools.quick_messages",
            Tool::Labels => "list.manage_labels",
            Tool::AutoReply => "autoreply.title",
        }
    }
}

/// The menu on the rail's Tools tile; returns the entry that was clicked.
pub fn popup(tile: &Response) -> Option<Tool> {
    let mut picked = None;
    egui::Popup::menu(tile).show(|ui| {
        ui.set_min_width(200.0);
        for tool in Tool::ALL {
            if ui.button(t(tool.label_key())).clicked() {
                picked = Some(tool);
                ui.close();
            }
        }
    });
    picked
}

/// The dialogs the menu opens (those that do not belong to the chat list).
#[derive(Default)]
pub struct ToolsUi {
    quick: Manager,
    pub(crate) auto_reply: crate::auto_reply_ui::AutoReplyUi,
}

impl ToolsUi {
    pub fn open_quick_messages(&mut self, core: &mut ModelCore) {
        self.quick.open(core.state());
        let command = core.state_mut().request_quick_messages();
        core.dispatch_all(command);
    }

    /// Draws the open dialogs.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.auto_reply.show(ctx, core);
        let mut out = Vec::new();
        egui::Area::new(egui::Id::unique("zalor-tools"))
            .order(egui::Order::Background)
            .interactable(false)
            .show(ctx, |ui| self.quick.show(ui, core.state(), &mut out));
        for output in out {
            let command: Option<Command> = match output {
                ComposerOutput::Quick(QuickAction::Save { id, keyword, text }) => {
                    core.state_mut().save_quick_message(id, &keyword, &text)
                }
                ComposerOutput::Quick(QuickAction::Delete(id)) => {
                    core.state_mut().delete_quick_message(id)
                }
                ComposerOutput::Request(Request::QuickMessages) => {
                    core.state_mut().request_quick_messages()
                }
                _ => None,
            };
            core.dispatch_all(command);
        }
    }
}
