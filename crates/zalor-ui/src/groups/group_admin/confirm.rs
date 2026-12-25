//! Confirmations: removing, blocking, handing over, taking a deputy's role away, leaving and
//! disbanding.

use egui::{Context, RichText, Ui};
use zalor_model::{AdminCommand, ConvId, State, UserId};

use super::members::{MembersDialog, Tab};
use super::{Dialog, Out};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::dropdown::Dropdown;
use crate::i18n::{t, tf};
use crate::theme;
use crate::tokens::space;

/// An open confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    Remove {
        conv: ConvId,
        user: UserId,
    },
    Block {
        conv: ConvId,
        user: UserId,
    },
    Transfer {
        conv: ConvId,
        user: UserId,
    },
    Demote {
        conv: ConvId,
        user: UserId,
    },
    Leave {
        conv: ConvId,
        silent: bool,
        busy: bool,
        /// The owner's choice of the next owner; `None` leaves it to the server.
        successor: Option<UserId>,
    },
    Disband {
        conv: ConvId,
        busy: bool,
    },
}

impl Confirm {
    pub fn leave(conv: ConvId) -> Self {
        Self::Leave {
            conv,
            silent: false,
            busy: false,
            successor: None,
        }
    }

    pub fn conv(&self) -> &ConvId {
        match self {
            Self::Remove { conv, .. }
            | Self::Block { conv, .. }
            | Self::Transfer { conv, .. }
            | Self::Demote { conv, .. }
            | Self::Leave { conv, .. }
            | Self::Disband { conv, .. } => conv,
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Remove { .. } => t("gadmin.remove_title"),
            Self::Block { .. } => t("gadmin.block_title"),
            Self::Transfer { .. } => t("gadmin.transfer_title"),
            Self::Demote { .. } => t("gadmin.demote_title"),
            Self::Leave { .. } => t("gadmin.leave_title"),
            Self::Disband { .. } => t("gadmin.disband_title"),
        }
    }

    fn confirm_label(&self) -> &'static str {
        match self {
            Self::Remove { .. } => t("gadmin.remove"),
            Self::Block { .. } => t("gadmin.block"),
            Self::Transfer { .. } => t("gadmin.transfer_confirm"),
            Self::Demote { .. } => t("gadmin.remove_admin"),
            Self::Leave { .. } => t("gadmin.leave_confirm"),
            Self::Disband { .. } => t("gadmin.disband_confirm"),
        }
    }

    /// The body text.
    fn body(&self, state: &State) -> String {
        let name = |u: &UserId| state.display_name(u).to_owned();
        match self {
            Self::Remove { user, .. } => tf("gadmin.remove_body", &[("name", &name(user))]),
            Self::Block { user, .. } => format!(
                "{}\n{}",
                tf("gadmin.block_body", &[("name", &name(user))]),
                t("gadmin.block_note")
            ),
            Self::Transfer { user, .. } => tf("gadmin.transfer_body", &[("name", &name(user))]),
            Self::Demote { user, .. } => tf("gadmin.demote_body", &[("name", &name(user))]),
            Self::Leave { conv, .. } => {
                let mut text = t("gadmin.leave_body").to_owned();
                if state.my_role(conv) == zalor_model::group_admin::Role::Owner
                    && !matches!(
                        self,
                        Self::Leave {
                            successor: Some(_),
                            ..
                        }
                    )
                {
                    text.push('\n');
                    text.push_str(t("gadmin.leave_owner"));
                }
                text
            }
            Self::Disband { conv, .. } => {
                let group = state.conversation(conv).map_or("", |c| c.name.as_str());
                format!("{group}\n{}", t("gadmin.disband_body"))
            }
        }
    }

    /// The command that confirming sends.
    pub(super) fn command(&self) -> AdminCommand {
        match self {
            Self::Remove { conv, user } => AdminCommand::Remove {
                conv: conv.clone(),
                users: vec![user.clone()],
            },
            Self::Block { conv, user } => AdminCommand::Block {
                conv: conv.clone(),
                users: vec![user.clone()],
            },
            Self::Transfer { conv, user } => AdminCommand::TransferOwner {
                conv: conv.clone(),
                user: user.clone(),
            },
            Self::Demote { conv, user } => AdminCommand::SetDeputy {
                conv: conv.clone(),
                user: user.clone(),
                deputy: false,
            },
            Self::Leave {
                conv,
                silent,
                successor: Some(user),
                ..
            } => AdminCommand::HandOverAndLeave {
                conv: conv.clone(),
                user: user.clone(),
                silent: *silent,
            },
            Self::Leave { conv, silent, .. } => AdminCommand::Leave {
                conv: conv.clone(),
                silent: *silent,
            },
            Self::Disband { conv, .. } => AdminCommand::Disband { conv: conv.clone() },
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self,
            Self::Leave { busy: true, .. } | Self::Disband { busy: true, .. }
        )
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        let body = self.body(state);
        let (title, label) = (self.title(), self.confirm_label());
        let mut mute_instead = false;
        let busy = self.busy();
        let (choice, ()) = ConfirmDialog::new("group-admin-confirm", title, label)
            .danger()
            .busy(busy)
            .show(ctx, |ui| {
                ui.label(body.as_str());
                if let Self::Leave {
                    conv,
                    silent,
                    successor,
                    ..
                } = self
                {
                    if state.my_role(conv) == zalor_model::group_admin::Role::Owner {
                        successor_picker(ui, state, conv, successor);
                    }
                    ui.add_space(space::M);
                    let id = egui::Id::unique("gadmin-leave-silent");
                    if Checkbox::new(id, *silent, t("gadmin.leave_silent"))
                        .show(ui)
                        .clicked()
                    {
                        *silent = !*silent;
                    }
                    crate::components::note::muted(ui, t("gadmin.leave_silent_note"));
                    ui.add_space(space::M);
                    mute_instead = Button::text(t("gadmin.leave_mute_instead"))
                        .show(ui)
                        .on_hover_text(t("gadmin.leave_mute_hint"))
                        .clicked();
                }
                if let Some(error) = error {
                    ui.add_space(space::M);
                    let red = theme::palette(ui).error;
                    ui.label(RichText::new(error).color(red));
                }
            });
        let confirmed = choice == Some(Choice::Confirm);
        if mute_instead {
            out.mute = Some(self.conv().clone());
            out.close = true;
        } else if confirmed {
            out.admin.push(self.command());
            match self {
                // Leaving and disbanding end with the group leaving the list (or an error that
                // says why not): the dialog stays until then.
                Self::Leave { busy, .. } | Self::Disband { busy, .. } => *busy = true,
                Self::Remove { conv, .. }
                | Self::Block { conv, .. }
                | Self::Transfer { conv, .. }
                | Self::Demote { conv, .. } => {
                    out.open = Some(Dialog::Members(MembersDialog::new(
                        conv.clone(),
                        Tab::Members,
                    )));
                }
            }
        } else if choice == Some(Choice::Cancel) {
            out.close = true;
            if let Self::Remove { conv, .. }
            | Self::Block { conv, .. }
            | Self::Transfer { conv, .. }
            | Self::Demote { conv, .. } = self
            {
                out.close = false;
                out.open = Some(Dialog::Members(MembersDialog::new(
                    conv.clone(),
                    Tab::Members,
                )));
            }
        }
        out
    }
}

/// "New owner": a member of the group, or left to the server.
fn successor_picker(ui: &mut Ui, state: &State, conv: &ConvId, successor: &mut Option<UserId>) {
    let Some(members) = state.composer().members(conv) else {
        return;
    };
    let me = state.account().map(|a| &a.user_id);
    ui.add_space(space::M);
    let random = t("gadmin.leave_owner_random");
    let mut options = vec![(None, random.to_owned())];
    options.extend(
        members
            .members
            .iter()
            .filter(|u| Some(*u) != me)
            .map(|u| (Some(u.clone()), state.display_name(u).to_owned())),
    );
    ui.label(t("gadmin.leave_new_owner"));
    Dropdown::new("leave-successor", t("gadmin.leave_new_owner"))
        .full_width()
        .show(ui, &options, successor);
}
