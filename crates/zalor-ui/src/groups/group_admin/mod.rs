//! Group administration in the UI (`docs/re/group-admin.md`): the member list with roles, the
//! group's settings, the join link, leaving and disbanding, and the storage view of shared
//! photos, files and links.
//!
//! [`GroupAdminUi`] owns the one open dialog. Other parts of the UI ask for a dialog with
//! [`request`] (a small bus on the egui context, so the info panel and the chat list's row menu
//! need no plumbing); the app calls [`GroupAdminUi::show`] once per frame, after everything else.
//! Links to `zalo.me/g/...` that a click would open in the browser open the join dialog instead.

mod analyzer;
mod confirm;
pub mod glyphs;
mod link;
mod members;
mod panel;
mod settings;
pub mod storage;
#[cfg(test)]
mod tests;

use crate::tokens::pad;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use egui::{Context, Id, RichText, Ui};
use zalor_model::group_admin::{AdminFailure, AdminWhat, NOT_ALLOWED, parse_group_link};
use zalor_model::{AdminCommand, Command, ConvId};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::theme;

pub use members::badge_of;
pub use panel::{rows, storage_link};
pub use storage::Tab as StorageTab;

/// A dialog somebody asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Members(ConvId),
    /// The member list, on the join requests.
    Requests(ConvId),
    Settings(ConvId),
    Link(ConvId),
    /// Join a group by link; a link that is already known fills the field.
    JoinLink(Option<String>),
    Leave(ConvId),
    Disband(ConvId),
    /// The community analyzer.
    Analyzer(ConvId),
    Storage(ConvId, StorageTab),
}

const BUS: &str = "zalor-group-admin-requests";

/// Asks [`GroupAdminUi`] to open a dialog.
pub fn request(ctx: &Context, request: Request) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))
            .push(request);
    });
}

fn take_requests(ctx: &Context) -> Vec<Request> {
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Request>>(Id::NULL.with(BUS))))
}

/// Group links a click wanted to open in the browser; they are taken from the frame's output.
fn take_group_links(ctx: &Context) -> Vec<String> {
    ctx.output_mut(|o| {
        let mut found = Vec::new();
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(open) if parse_group_link(&open.url).is_some() => {
                found.push(open.url.clone());
                false
            }
            _ => true,
        });
        found
    })
}

/// The open dialog.
pub(crate) enum Dialog {
    Members(members::MembersDialog),
    Settings(settings::SettingsDialog),
    Link(link::LinkDialog),
    Join(link::JoinDialog),
    Confirm(confirm::Confirm),
    Storage(storage::StorageView),
    Analyzer(analyzer::AnalyzerDialog),
}

impl Dialog {
    fn conv(&self) -> Option<&ConvId> {
        match self {
            Self::Members(d) => Some(&d.conv),
            Self::Settings(d) => Some(&d.conv),
            Self::Link(d) => Some(&d.conv),
            Self::Join(_) => None,
            Self::Confirm(c) => Some(c.conv()),
            Self::Storage(v) => Some(&v.conv),
            Self::Analyzer(d) => Some(&d.conv),
        }
    }
}

/// What a dialog frame asks for.
#[derive(Default)]
pub(crate) struct Out {
    pub close: bool,
    pub admin: Vec<AdminCommand>,
    pub raw: Vec<Command>,
    /// A file to open, `(url, name)`: the app asks about unusual types first.
    pub open_file: Option<(String, String)>,
    /// Replaces this dialog.
    pub open: Option<Dialog>,
    /// The settings dialog wants a photo.
    pub pick_photo: bool,
    /// The storage view wants the page before the oldest loaded message.
    pub older: Option<ConvId>,
    /// Messages (conversation, row) the storage view deletes for the account only.
    pub delete: Vec<(ConvId, u64)>,
    /// Messages of a conversation the storage view wants forwarded.
    pub forward: Option<(ConvId, Vec<u64>)>,
    /// Mute this group instead of leaving it.
    pub mute: Option<ConvId>,
}

/// The side margin of a dialog's body, around whatever `body` adds (long text wraps).
pub(crate) fn pad<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::XL, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// A red error line, when there is one.
pub(crate) fn error_line(ui: &mut Ui, error: Option<&str>) {
    if let Some(error) = error {
        let red = theme::palette(ui).error;
        pad(ui, |ui| ui.label(RichText::new(error).color(red)));
    }
}

/// What a failed command says to the user.
fn failure_text(f: &AdminFailure) -> String {
    if f.reason == NOT_ALLOWED {
        return t("gadmin.err_permission").to_owned();
    }
    let what = match f.what {
        AdminWhat::Load => t("gadmin.fail_load"),
        AdminWhat::Rename => t("gadmin.fail_rename"),
        AdminWhat::Description => t("gadmin.fail_description"),
        AdminWhat::Avatar => t("gadmin.fail_avatar"),
        AdminWhat::Role => t("gadmin.fail_role"),
        AdminWhat::Owner => t("gadmin.fail_owner"),
        AdminWhat::Remove => t("gadmin.fail_remove"),
        AdminWhat::Block => t("gadmin.fail_block"),
        AdminWhat::Unblock => t("gadmin.fail_unblock"),
        AdminWhat::Settings => t("gadmin.fail_settings"),
        AdminWhat::Review => t("gadmin.fail_review"),
        AdminWhat::Link => t("gadmin.fail_link"),
        AdminWhat::Join => t("gadmin.fail_join"),
        AdminWhat::Leave => t("gadmin.fail_leave"),
        AdminWhat::Disband => t("gadmin.fail_disband"),
    };
    tf("gadmin.failed", &[("what", what), ("reason", &f.reason)])
}

/// The dialogs of group administration.
#[derive(Default)]
pub struct GroupAdminUi {
    dialog: Option<Dialog>,
    /// Whether the dialog's chat was already a hidden one when it opened (seen through the
    /// PIN): one hidden later takes its dialog with it.
    opened_hidden: bool,
    /// The last failure, shown in the dialog until it closes.
    error: Option<String>,
    /// A photo being picked for the group of the settings dialog.
    pick: Option<Receiver<Vec<PathBuf>>>,
    /// A file the storage view asked to open.
    open_file: Option<(String, String)>,
    /// Messages the storage view wants forwarded.
    forward: Option<(ConvId, Vec<u64>)>,
    mutes: Vec<crate::mute::MuteRequest>,
}

impl GroupAdminUi {
    /// The file to open, once.
    pub(crate) fn take_open_file(&mut self) -> Option<(String, String)> {
        self.open_file.take()
    }

    /// The messages to forward, once.
    pub(crate) fn take_forward(&mut self) -> Option<(ConvId, Vec<u64>)> {
        self.forward.take()
    }

    /// Opens what `request` asks for and loads what it needs.
    pub fn open(&mut self, core: &mut ModelCore, request: Request) {
        self.error = None;
        let dialog = match request {
            Request::Members(conv) => {
                Self::load(core, &conv);
                Dialog::Members(members::MembersDialog::new(conv, members::Tab::Members))
            }
            Request::Requests(conv) => {
                Self::load(core, &conv);
                Dialog::Members(members::MembersDialog::new(conv, members::Tab::Requests))
            }
            Request::Settings(conv) => {
                Self::load(core, &conv);
                Dialog::Settings(settings::SettingsDialog::new(conv, core.state()))
            }
            Request::Analyzer(conv) => {
                Self::load(core, &conv);
                Self::send(core, AdminCommand::Analyze { conv: conv.clone() });
                Dialog::Analyzer(analyzer::AnalyzerDialog::new(conv))
            }
            Request::Link(conv) => {
                Self::load(core, &conv);
                Dialog::Link(link::LinkDialog::new(conv))
            }
            Request::JoinLink(link) => Dialog::Join(link::JoinDialog::new(link)),
            Request::Leave(conv) => {
                // The owner picks who takes over.
                if core.state().my_role(&conv) == zalor_model::group_admin::Role::Owner {
                    let roster = core.state_mut().request_group_members(&conv);
                    core.dispatch_all(roster);
                }
                Dialog::Confirm(confirm::Confirm::leave(conv))
            }
            Request::Disband(conv) => {
                Dialog::Confirm(confirm::Confirm::Disband { conv, busy: false })
            }
            Request::Storage(conv, tab) => Dialog::Storage(storage::StorageView::new(conv, tab)),
        };
        self.opened_hidden = dialog.conv().is_some_and(|c| core.state().is_hidden(c));
        self.dialog = Some(dialog);
    }

    /// The roster and the group's other data, once per opening.
    fn load(core: &mut ModelCore, conv: &ConvId) {
        let roster = core.state_mut().request_group_members(conv);
        let load = core
            .state_mut()
            .admin_command(AdminCommand::Load { conv: conv.clone() });
        core.dispatch_all(roster.into_iter().chain(load));
    }

    fn send(core: &mut ModelCore, command: AdminCommand) {
        if let Some(command) = core.state_mut().admin_command(command) {
            core.dispatch(command);
        }
    }

    /// One frame: opens what was asked for, draws the dialog and sends what it asks.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        for r in take_requests(ctx) {
            self.open(core, r);
        }
        if let Some(link) = take_group_links(ctx).into_iter().next() {
            self.open(core, Request::JoinLink(Some(link)));
        }
        if let Some(failure) = core.state_mut().take_admin_failure() {
            self.error = Some(failure_text(&failure));
        }
        if self
            .dialog
            .as_ref()
            .and_then(Dialog::conv)
            .is_some_and(|c| {
                core.state().conversation(c).is_none()
                    || !self.opened_hidden && core.state().is_hidden(c)
            })
        {
            // The group is gone (left, disbanded here) or hidden since: nothing to show.
            self.dialog = None;
        }
        self.take_photo(core);
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let state = core.state();
        let error = self.error.as_deref();
        let out = match dialog {
            Dialog::Members(d) => d.show(ctx, state, error),
            Dialog::Settings(d) => d.show(ctx, state, error),
            Dialog::Link(d) => d.show(ctx, state, error),
            Dialog::Join(d) => d.show(ctx, state, error),
            Dialog::Analyzer(d) => d.show(ctx, state, error),
            Dialog::Confirm(c) => c.show(ctx, state, error),
            Dialog::Storage(v) => v.show(ctx, state),
        };
        if out.pick_photo && self.pick.is_none() {
            self.pick = Some(crate::attach::pick::spawn_dialog(
                crate::attach::pick::PickKind::Photos,
            ));
        }
        for command in out.admin {
            self.error = None;
            Self::send(core, command);
        }
        core.dispatch_all(out.raw);
        if out.open_file.is_some() {
            self.open_file = out.open_file;
        }
        if out.forward.is_some() {
            self.forward = out.forward;
        }
        if let Some(conv) = out.older {
            let older = core
                .state_mut()
                .request_older_at(&conv, crate::time_fmt::now());
            core.dispatch_all(older);
        }
        for (conv, uid) in out.delete {
            let delete = core.state_mut().delete_for_me(&conv, uid);
            core.dispatch_all(delete);
        }
        if let Some(conv) = out.mute {
            self.mutes.push(crate::mute::MuteRequest {
                conv: conv.to_string(),
                choice: Some(crate::mute::MuteChoice::Forever),
                exceptions: None,
            });
        }
        if let Some(next) = out.open {
            self.dialog = Some(next);
        } else if out.close {
            self.dialog = None;
            self.error = None;
        }
    }

    /// Mutes asked for in the leave dialog.
    pub(crate) fn take_mutes(&mut self) -> Vec<crate::mute::MuteRequest> {
        std::mem::take(&mut self.mutes)
    }

    /// A picked photo becomes the group's picture.
    fn take_photo(&mut self, core: &mut ModelCore) {
        let Some(rx) = &self.pick else {
            return;
        };
        let Ok(paths) = rx.try_recv() else {
            return;
        };
        self.pick = None;
        let (Some(Dialog::Settings(d)), Some(path)) = (&self.dialog, paths.into_iter().next())
        else {
            return;
        };
        let conv = d.conv.clone();
        match std::fs::read(&path) {
            Ok(image) => Self::send(core, AdminCommand::SetAvatar { conv, image }),
            Err(e) => {
                self.error = Some(tf("newgroup.err_photo", &[("e", &e.to_string())]));
            }
        }
    }
}
