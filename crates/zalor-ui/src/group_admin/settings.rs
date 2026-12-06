//! The group's settings: name, description and photo, who may do what, membership approval,
//! highlighted admin messages, history for new members and the join link.

use egui::{Context, RichText, Ui, vec2};
use zalor_model::group_admin::{Action, GroupSettings};
use zalor_model::{AdminCommand, ConvId, State};

use super::{Out, Request, error_line, request};
use crate::i18n::{t, tf};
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
        let p = theme::palette(ui);
        let conv = self.conv.clone();
        let admin = state.may(&conv, Action::Manage);
        let may_info = state.may(&conv, Action::ChangeInfo);
        let settings = state.group_settings(&conv);
        let current_name = state.conversation(&conv).map_or("", |c| c.name.as_str());
        let current_desc = state
            .group_admin()
            .info(&conv)
            .map_or("", |i| i.description.as_str());
        ui.add_space(8.0);
        error_line(ui, error);
        section_title(ui, t("gadmin.group_name"));
        pad(ui, |ui| {
            ui.add_enabled(
                may_info,
                egui::TextEdit::singleline(&mut self.name).desired_width(ui.available_width()),
            );
        });
        section_title(ui, t("gadmin.group_description"));
        pad(ui, |ui| {
            ui.add_enabled(
                may_info,
                egui::TextEdit::multiline(&mut self.description)
                    .desired_rows(3)
                    .desired_width(ui.available_width()),
            );
        });
        ui.add_space(6.0);
        pad(ui, |ui| {
            let name_changed = self.name.trim() != current_name && !self.name.trim().is_empty();
            let desc_changed = self.description != current_desc;
            if ui
                .add_enabled(
                    may_info && (name_changed || desc_changed),
                    egui::Button::new(RichText::new(t("common.save")).color(p.on_primary))
                        .fill(p.primary),
                )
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
            if ui
                .add_enabled(may_info, egui::Button::new(t("gadmin.change_photo")))
                .clicked()
            {
                out.pick_photo = true;
            }
        });
        if !may_info {
            note(ui, t("gadmin.info_locked"));
        }
        ui.add_space(6.0);
        ui.separator();
        section_title(ui, t("gadmin.members_may"));
        for toggle in Toggle::MEMBERS {
            switch(ui, state, &conv, toggle, &settings, admin, out);
        }
        ui.add_space(4.0);
        ui.separator();
        for toggle in Toggle::OTHER {
            switch(ui, state, &conv, toggle, &settings, admin, out);
        }
        self.link_row(ui, state, admin, out);
        if !admin {
            note(ui, t("gadmin.settings_locked"));
        }
        ui.add_space(8.0);
    }

    fn link_row(&self, ui: &mut Ui, state: &State, admin: bool, out: &mut Out) {
        let link = state
            .group_admin()
            .info(&self.conv)
            .and_then(|i| i.link.clone());
        let mut on = link.as_ref().is_some_and(|l| l.enabled);
        let was = on;
        pad(ui, |ui| {
            if ui
                .add_enabled(admin, egui::Checkbox::new(&mut on, t("gadmin.set_link")))
                .changed()
                && on != was
            {
                out.admin.push(if on {
                    AdminCommand::EnableLink {
                        conv: self.conv.clone(),
                    }
                } else {
                    AdminCommand::DisableLink {
                        conv: self.conv.clone(),
                    }
                });
            }
            if ui.link(t("gadmin.open_link_page")).clicked() {
                request(&ui.ctx().clone(), Request::Link(self.conv.clone()));
            }
        });
        let pending = state
            .group_admin()
            .info(&self.conv)
            .map_or(0, |i| i.pending.len());
        if admin && pending > 0 {
            pad(ui, |ui| {
                let text = tf("gadmin.requests_waiting", &[("n", &pending.to_string())]);
                if ui.link(text).clicked() {
                    request(&ui.ctx().clone(), Request::Requests(self.conv.clone()));
                }
            });
        }
    }
}

fn switch(
    ui: &mut Ui,
    _state: &State,
    conv: &ConvId,
    toggle: Toggle,
    settings: &GroupSettings,
    enabled: bool,
    out: &mut Out,
) {
    let mut value = toggle_value(settings, toggle);
    pad(ui, |ui| {
        if ui
            .add_enabled(enabled, egui::Checkbox::new(&mut value, toggle.label()))
            .changed()
        {
            out.admin.push(AdminCommand::UpdateSettings {
                conv: conv.clone(),
                settings: with_toggle(settings, toggle, value),
            });
        }
    });
}

fn pad(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        body(ui);
    });
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    pad(ui, |ui| {
        ui.label(RichText::new(text).font(theme::semibold(14.0)));
    });
}

fn note(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui);
    pad(ui, |ui| {
        ui.label(RichText::new(text).color(p.text_secondary));
    });
}
