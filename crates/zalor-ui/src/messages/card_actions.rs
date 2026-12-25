//! What a click on an Official Account's button, row or quick-reply chip does, and `zalo.me`
//! links clicked inside zalor.
//!
//! Widgets [`request`] an action on the egui context; [`CardActions::show`] carries it out once
//! per frame. Nothing is sent, dialled or texted without a click: a keyword goes straight to an
//! Official Account (as the official client does) and is confirmed everywhere else; calls and
//! SMS are always confirmed.

use crate::tokens::{pad, radius};
use std::fmt::Write as _;

use egui::{Context, Id, Ui};
use zalor_model::contacts::Lookup;
use zalor_model::links::{Link, parse_link};
use zalor_model::{CardAction, ConvId, ConversationKind, QuickReply, SpecialChat, State};

use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::contacts::ContactsView;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::space;
use crate::{input_mode, modal, theme, time_fmt};

const BUS: &str = "zalor-card-actions";

/// Asks for `action` to be carried out.
pub(crate) fn request(ctx: &Context, action: CardAction) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<CardAction>>(Id::NULL.with(BUS))
            .push(action);
    });
}

fn take(ctx: &Context) -> Vec<CardAction> {
    ctx.data_mut(|d| {
        std::mem::take(d.get_temp_mut_or_default::<Vec<CardAction>>(Id::NULL.with(BUS)))
    })
}

/// Whether a link may be handed to the system (web, mail, phone, a place on the map). Links come from other people (link cards,
/// attachments, Official Account cards): anything but these would open local files or start
/// whatever program claims the scheme.
pub(crate) fn may_open(url: &str) -> bool {
    // A map app: only the shape zalor itself writes, two points and nothing else.
    if let Some(geo) = url.strip_prefix("geo:") {
        return geo
            .chars()
            .all(|c| c.is_ascii_digit() || ".,-?q=".contains(c));
    }
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto", "tel", "sms"]
            .iter()
            .any(|ok| scheme.eq_ignore_ascii_case(ok))
    })
}

/// Drops the links of the frame's output that [`may_open`] refuses.
fn drop_unsafe_links(ctx: &Context) {
    ctx.output_mut(|o| {
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(open) if !may_open(&open.url) => {
                log::warn!("not opening a link that is not a web, mail or phone address");
                false
            }
            _ => true,
        });
    });
}

/// Person and username links a click wanted to open in the browser; they are taken from the
/// frame's output. Group links belong to `group_admin`.
fn take_links(ctx: &Context) -> Vec<(String, Link)> {
    ctx.output_mut(|o| {
        let mut found = Vec::new();
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(open) if open.url.starts_with("http") => {
                match parse_link(&open.url) {
                    Some(link @ (Link::Phone(_) | Link::Username(_))) => {
                        found.push((open.url.clone(), link));
                        false
                    }
                    _ => true,
                }
            }
            _ => true,
        });
        found
    })
}

/// The chips of the open conversation's last message, when it is theirs.
fn quick_replies<'a>(state: &'a State, conv: &ConvId) -> &'a [QuickReply] {
    let last = state.messages(conv).and_then(|w| w.last());
    match last {
        Some(m) if !m.outgoing => m.body.quick_replies(),
        _ => &[],
    }
}

/// The row of chips above the composer, as the phone app shows it.
pub(crate) fn quick_reply_bar(ui: &mut Ui, state: &State, conv: &ConvId) {
    let replies = quick_replies(state, conv);
    if replies.is_empty() {
        return;
    }
    let p = theme::palette(ui);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::M, pad::S))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(space::S, space::S);
                for reply in replies {
                    let label = egui::RichText::new(&reply.title).color(p.primary);
                    let chip = egui::Button::new(label)
                        .min_size(egui::vec2(0.0, input_mode::target(ui.ctx(), 0.0)))
                        .corner_radius(radius::LARGE)
                        .fill(p.input_bg)
                        .truncate();
                    if ui.add(chip).clicked() {
                        request(ui.ctx(), reply.action.clone());
                    }
                }
            });
        });
}

/// Where the window should go after an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nav {
    Messages,
    Contacts,
}

/// Something the user must confirm first.
enum Confirm {
    Send { conv: ConvId, texts: Vec<String> },
    Phone { number: String, url: String },
}

zalo_redact::redacted_debug!(
    enum Confirm {
        Send,
        Phone,
    }
);

#[derive(Default)]
pub(crate) struct CardActions {
    confirm: Option<Confirm>,
    /// A username link being looked up: the name and the link, opened in the browser should
    /// nobody be found.
    link: Option<(String, String)>,
}

fn sms_url(number: &str, body: &str) -> String {
    if body.is_empty() {
        return format!("sms:{number}");
    }
    let mut encoded = String::new();
    for b in body.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(b));
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    format!("sms:{number}?body={encoded}")
}

fn send(core: &mut ModelCore, conv: &ConvId, texts: &[String]) {
    for text in texts {
        let command = core.state_mut().send_text(conv, text, time_fmt::now());
        core.dispatch_all(command);
    }
}

impl CardActions {
    /// Call every frame, after everything that can request an action or open a link.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        core: &mut ModelCore,
        contacts: &mut ContactsView,
    ) -> Option<Nav> {
        let mut nav = None;
        for action in take(ctx) {
            nav = self.run(ctx, core, contacts, action).or(nav);
        }
        drop_unsafe_links(ctx);
        let missed = self.missed_link(core.state());
        if let Some((url, link)) = take_links(ctx).into_iter().next() {
            let who = match link {
                Link::Phone(who) => who,
                Link::Username(who) => {
                    self.link = Some((who.clone(), url));
                    who
                }
                Link::Group(_) | Link::CreateGroup => return nav,
            };
            contacts.find_phone(core, &who);
            nav = Some(Nav::Contacts);
        }
        // Opened after the links were taken, so it is not taken again.
        if let Some(url) = missed {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        self.dialog(ctx, core);
        nav
    }

    /// The link to open in the browser because its lookup found nobody.
    fn missed_link(&mut self, state: &State) -> Option<String> {
        let (name, _) = self.link.as_ref()?;
        match state.contacts().lookup() {
            Lookup::Searching { phone } if phone == name => None,
            Lookup::NotFound { phone } | Lookup::Failed { phone, .. } if phone == name => {
                self.link.take().map(|(_, url)| url)
            }
            _ => {
                self.link = None;
                None
            }
        }
    }

    fn run(
        &mut self,
        ctx: &Context,
        core: &mut ModelCore,
        contacts: &mut ContactsView,
        action: CardAction,
    ) -> Option<Nav> {
        match action {
            CardAction::Open(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            CardAction::Copy(text) => ctx.copy_text(text),
            CardAction::Send(texts) => {
                let conv = core.state().active().cloned()?;
                let c = core.state().conversation(&conv)?;
                if matches!(c.special, SpecialChat::Official { .. }) {
                    send(core, &conv, &texts);
                } else if matches!(c.kind, ConversationKind::Direct { .. }) {
                    self.confirm = Some(Confirm::Send { conv, texts });
                }
            }
            CardAction::Profile(user) => {
                let command = core.state_mut().request_details(&user);
                core.dispatch_all(command);
                contacts.open_profile(user);
            }
            CardAction::Chat(user) => {
                let (_, commands) = core.state_mut().open_direct(&user, None, None)?;
                core.dispatch_all(commands);
                return Some(Nav::Messages);
            }
            CardAction::Call(number) => {
                let url = format!("tel:{number}");
                self.confirm = Some(Confirm::Phone { number, url });
            }
            CardAction::Sms { number, body } => {
                let url = sms_url(&number, &body);
                self.confirm = Some(Confirm::Phone { number, url });
            }
        }
        None
    }

    fn dialog(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        let (title, body) = match confirm {
            Confirm::Send { texts, .. } => (
                t("card.send_title"),
                tf("card.send_body", &[("text", &texts.join("\n"))]),
            ),
            Confirm::Phone { number, .. } => (t("card.phone_title"), number.clone()),
        };
        let mut done = false;
        let closed = match confirm {
            Confirm::Send { conv, texts } => {
                let (choice, ()) = ConfirmDialog::new("card-action", title, t("card.send"))
                    .width(360.0)
                    .show(ctx, |ui| {
                        ui.label(&body);
                    });
                if choice == Some(Choice::Confirm) {
                    send(core, conv, texts);
                }
                choice.is_some()
            }
            Confirm::Phone { number, url } => {
                let ((), closed) = modal::show(ctx, "card-action", title, 360.0, true, |ui| {
                    egui::Frame::new().inner_margin(pad::XL).show(ui, |ui| {
                        ui.label(&body);
                        ui.add_space(space::L);
                        ui.horizontal_wrapped(|ui| {
                            if Button::primary(t("card.open")).show(ui).clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                done = true;
                            }
                            if Button::secondary(t("card.copy_number")).show(ui).clicked() {
                                ui.ctx().copy_text(number.clone());
                                done = true;
                            }
                        });
                    });
                });
                closed
            }
        };
        if done || closed {
            self.confirm = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_sms_body_is_escaped() {
        assert_eq!(sms_url("8", ""), "sms:8");
        assert_eq!(sms_url("8", "a b&c"), "sms:8?body=a%20b%26c");
    }

    #[test]
    fn only_web_mail_and_phone_links_reach_the_system() {
        let ctx = Context::default();
        for url in [
            "https://example.com",
            "HTTP://example.com",
            "tel:19001000",
            "file:///etc/passwd",
            "/usr/bin/xterm",
            "smb://host/share",
            "ms-msdt:/id",
            "zalo://x",
            "javascript:alert(1)",
        ] {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        drop_unsafe_links(&ctx);
        let left: Vec<String> = ctx.output(|o| {
            o.commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                    _ => None,
                })
                .collect()
        });
        assert_eq!(
            left,
            ["https://example.com", "HTTP://example.com", "tel:19001000"]
        );
    }

    #[test]
    fn takes_person_links_and_leaves_the_rest() {
        let ctx = Context::default();
        for url in [
            "https://zalo.me/0912345678",
            "https://zalo.me/tiki.vn",
            "https://zalo.me/g/abc123",
            "https://example.com/tiki.vn",
        ] {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        let taken: Vec<Link> = take_links(&ctx).into_iter().map(|(_, l)| l).collect();
        assert_eq!(
            taken,
            [
                Link::Phone("0912345678".into()),
                Link::Username("tiki.vn".into())
            ]
        );
        assert_eq!(ctx.output(|o| o.commands.len()), 2);
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_card_question_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut cards = CardActions {
            confirm: Some(Confirm::Send {
                conv: zalor_model::ConvId::new("u:2"),
                texts: vec!["Một câu trả lời đủ dài để phải xuống dòng".into()],
            }),
            ..CardActions::default()
        };
        fits_a_finger("card-action", |ui| {
            cards.dialog(ui.ctx(), &mut core);
        });
    }
}
