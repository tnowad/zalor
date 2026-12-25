//! The group's settings: name, description and photo, who may do what, membership approval,
//! highlighted admin messages, history for new members and the join link.

use egui::{Context, Id, RichText, Ui};
use zalor_model::group_admin::{Action, GroupSettings};
use zalor_model::{AdminCommand, ConvId, State};

use super::{Out, Request, error_line, pad, request};
use crate::components::button::Button;
use crate::components::section;
use crate::components::switch::Switch;
use crate::components::text_area::TextArea;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::tokens::space;
use crate::{modal, theme};

pub struct SettingsDialog {
    pub conv: ConvId,
    name: String,
    description: String,
    /// The description loaded last, so a late answer fills the field once.
    description_from: Option<String>,
}

/// The switches of `s` after flipping `which` to `value`: what `UpdateSettings` carries.
pub fn with_toggle(s: &GroupSettings, which: Toggle, value: bool) -> GroupSettings {
    let mut s = *s;
    match which {
        // The members' switches are the inverse of the locks.
        Toggle::MembersChangeInfo => s.block_name = !value,
        Toggle::MembersPin => s.set_topic_only = !value,
        Toggle::MembersNotes => s.lock_create_post = !value,
        Toggle::MembersPolls => s.lock_create_poll = !value,
        Toggle::MembersSend => s.lock_send_msg = !value,
        Toggle::MembersSeeAll => s.lock_view_member = !value,
        Toggle::Highlight => s.sign_admin_msg = value,
        Toggle::Approval => s.join_appr = value,
        Toggle::History => s.enable_msg_history = value,
    }
    s
}

/// The value of `which` in `s`, as the switch shows it.
pub fn toggle_value(s: &GroupSettings, which: Toggle) -> bool {
    match which {
        Toggle::MembersChangeInfo => !s.block_name,
        Toggle::MembersPin => !s.set_topic_only,
        Toggle::MembersNotes => !s.lock_create_post,
        Toggle::MembersPolls => !s.lock_create_poll,
        Toggle::MembersSend => !s.lock_send_msg,
        Toggle::MembersSeeAll => !s.lock_view_member,
        Toggle::Highlight => s.sign_admin_msg,
        Toggle::Approval => s.join_appr,
        Toggle::History => s.enable_msg_history,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    MembersChangeInfo,
    MembersPin,
    MembersNotes,
    MembersPolls,
    MembersSend,
    MembersSeeAll,
    Highlight,
    Approval,
    History,
}

impl Toggle {
    fn label(self) -> &'static str {
        match self {
            Self::MembersChangeInfo => t("gadmin.set_info"),
            Self::MembersPin => t("gadmin.set_pin"),
            Self::MembersNotes => t("gadmin.set_notes"),
            Self::MembersPolls => t("gadmin.set_polls"),
            Self::MembersSend => t("gadmin.set_send"),
            Self::MembersSeeAll => t("gadmin.set_see_members"),
            Self::Highlight => t("gadmin.set_highlight"),
            Self::Approval => t("gadmin.set_approval"),
            Self::History => t("gadmin.set_history"),
        }
    }

    pub const MEMBERS: [Self; 6] = [
        Self::MembersChangeInfo,
        Self::MembersPin,
        Self::MembersNotes,
        Self::MembersPolls,
        Self::MembersSend,
        Self::MembersSeeAll,
    ];
    pub const OTHER: [Self; 3] = [Self::Highlight, Self::Approval, Self::History];
}

impl SettingsDialog {
    pub fn new(conv: ConvId, state: &State) -> Self {
        Self {
            name: state
                .conversation(&conv)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            conv,
            description: String::new(),
            description_from: None,
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, state: &State, error: Option<&str>) -> Out {
        let mut out = Out::default();
        // The description arrives with the load: fill the field once, and again when another
        // admin changes it while the user is not typing.
        let loaded = state
            .group_admin()
            .info(&self.conv)
            .filter(|i| i.loaded)
            .map(|i| i.description.clone());
        if loaded != self.description_from
            && let Some(d) = &loaded
        {
            self.description.clone_from(d);
            self.description_from = loaded;
        }
        let ((), closed) = modal::show(
            ctx,
            "group-admin-settings",
            t("gadmin.settings_title"),
            460.0,
            true,
            |ui| {
                self.body(ui, state, error, &mut out);
            },
        );
        out.close |= closed;
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, error: Option<&str>, out: &mut Out) {
        let conv = self.conv.clone();
        let admin = state.may(&conv, Action::Manage);
        let may_info = state.may(&conv, Action::ChangeInfo);
        let settings = state.group_settings(&conv);
        let current_name = state.conversation(&conv).map_or("", |c| c.name.as_str());
        let current_desc = state
            .group_admin()
            .info(&conv)
            .map_or("", |i| i.description.as_str());
        ui.add_space(space::M);
        error_line(ui, error);
        title(ui, t("gadmin.group_name"));
        pad(ui, |ui| {
            TextField::new("group-settings-name", &mut self.name)
                .name(t("gadmin.group_name"))
                .enabled(may_info)
                .show(ui);
        });
        title(ui, t("gadmin.group_description"));
        pad(ui, |ui| {
            let name = t("gadmin.group_description");
            TextArea::new("group-settings-description", name, &mut self.description)
                .enabled(may_info)
                .show(ui);
        });
        ui.add_space(space::S);
        pad(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let name_changed = self.name.trim() != current_name && !self.name.trim().is_empty();
                let desc_changed = self.description != current_desc;
                if Button::primary(t("common.save"))
                    .enabled(may_info && (name_changed || desc_changed))
                    .show(ui)
                    .clicked()
                {
                    if name_changed {
                        out.admin.push(AdminCommand::Rename {
                            conv: conv.clone(),
                            name: self.name.trim().to_owned(),
                        });
                    }
                    if desc_changed {
                        out.admin.push(AdminCommand::SetDescription {
                            conv: conv.clone(),
                            description: self.description.clone(),
                        });
                    }
                }
                if Button::secondary(t("gadmin.change_photo"))
                    .enabled(may_info)
                    .show(ui)
                    .clicked()
                {
                    out.pick_photo = true;
                }
            });
        });
        if !may_info {
            note(ui, t("gadmin.info_locked"));
        }
        ui.add_space(space::S);
        ui.separator();
        title(ui, t("gadmin.members_may"));
        for toggle in Toggle::MEMBERS {
            switch(ui, &conv, toggle, &settings, admin, out);
        }
        ui.add_space(space::XS);
        ui.separator();
        for toggle in Toggle::OTHER {
            switch(ui, &conv, toggle, &settings, admin, out);
        }
        self.link_row(ui, state, admin, out);
        if !admin {
            note(ui, t("gadmin.settings_locked"));
        }
        ui.add_space(space::M);
    }

    fn link_row(&self, ui: &mut Ui, state: &State, admin: bool, out: &mut Out) {
        let on = state
            .group_admin()
            .info(&self.conv)
            .and_then(|i| i.link.as_ref())
            .is_some_and(|l| l.enabled);
        pad(ui, |ui| {
            let id = Id::unique("gadmin-link-switch");
            if Switch::new(id, on)
                .enabled(admin)
                .show_row(ui, t("gadmin.set_link"), None)
                .clicked()
            {
                out.admin.push(if on {
                    AdminCommand::DisableLink {
                        conv: self.conv.clone(),
                    }
                } else {
                    AdminCommand::EnableLink {
                        conv: self.conv.clone(),
                    }
                });
            }
            if Button::text(t("gadmin.open_link_page")).show(ui).clicked() {
                request(&ui.ctx().clone(), Request::Link(self.conv.clone()));
            }
            let pending = state
                .group_admin()
                .info(&self.conv)
                .map_or(0, |i| i.pending.len());
            if admin && pending > 0 {
                let text = tf("gadmin.requests_waiting", &[("n", &pending.to_string())]);
                if Button::text(&text).show(ui).clicked() {
                    request(&ui.ctx().clone(), Request::Requests(self.conv.clone()));
                }
            }
        });
    }
}

fn switch(
    ui: &mut Ui,
    conv: &ConvId,
    toggle: Toggle,
    settings: &GroupSettings,
    enabled: bool,
    out: &mut Out,
) {
    let value = toggle_value(settings, toggle);
    pad(ui, |ui| {
        let id = Id::unique(("gadmin-toggle", toggle.label()));
        if Switch::new(id, value)
            .enabled(enabled)
            .show_row(ui, toggle.label(), None)
            .clicked()
        {
            out.admin.push(AdminCommand::UpdateSettings {
                conv: conv.clone(),
                settings: with_toggle(settings, toggle, !value),
            });
        }
    });
}

fn title(ui: &mut Ui, text: &str) {
    pad(ui, |ui| section::title(ui, text));
}

fn note(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    pad(ui, |ui| {
        ui.label(RichText::new(text).color(p.text_secondary));
    });
}
