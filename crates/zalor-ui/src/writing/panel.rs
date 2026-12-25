//! The writing tools' windows: "Send later" and the list of what is planned, the own quick
//! messages with their file, and the question before a send.

use chrono::{Local, TimeZone};
use egui::{Context, Id, Ui};
use zalor_model::writing::{LocalQuick, MAX_TEXT, PlanState, Planned, WritingOp};
use zalor_model::{ConvId, State, Timestamp};

use super::library;
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::list_row::ListRow;
use crate::components::note;
use crate::components::switch::Switch;
use crate::components::tabs;
use crate::components::text_area::TextArea;
use crate::components::text_field::{FieldStyle, TextField};
use crate::conversation::composer::Draft;
use crate::group_tools::time::{Quick, TimeInput};
use crate::i18n::{t, tf};
use crate::modal;
use crate::tokens::space;

const WIDTH: f32 = 440.0;

/// What was done in a window.
#[allow(
    clippy::large_enum_variant,
    reason = "a handful at most, for one frame"
)]
pub(crate) enum Done {
    Op(WritingOp),
    /// Put this quick message into the input.
    Insert(String),
}

/// "Send later": for the draft, or a new time for a planned one.
pub(crate) struct Schedule {
    pub replan: Option<u64>,
    time: TimeInput,
}

zalo_redact::redacted_debug!(
    struct Schedule { replan }
);

impl Schedule {
    pub(crate) fn new(replan: Option<u64>) -> Self {
        Self {
            replan,
            time: TimeInput {
                quick: Quick::In60,
                ..TimeInput::default()
            },
        }
    }

    /// `false` closes the window.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        conv: &ConvId,
        draft: &mut Draft,
        now: Timestamp,
        marked: bool,
        out: &mut Vec<Done>,
    ) -> bool {
        let marked = marked && self.replan.is_none();
        let at = self.time.resolve(now).filter(|at| at.0 > now.0);
        let (footer, closed) = modal::show_form(
            ctx,
            "zalor-send-later",
            t("writing.send_later"),
            WIDTH,
            true,
            &mut self.time,
            |ui, time| {
                crate::components::dialog::body(ui, |ui| {
                    ui.add(egui::Label::new(t("writing.later_explains")).wrap());
                    if marked {
                        note::muted(ui, t("writing.mark_not_planned"));
                    }
                    ui.add_space(space::M);
                    time.show(ui, "writing-later");
                });
            },
            |ui, _| {
                Footer::new(t("writing.plan"))
                    .enabled(at.is_some())
                    .show(ui)
            },
        );
        match footer {
            Some(Choice::Confirm) => {
                let Some(at) = at else {
                    return true;
                };
                out.push(Done::Op(if let Some(id) = self.replan {
                    WritingOp::Replan(id, at.0)
                } else {
                    let (text, quote, _) = draft.take();
                    WritingOp::Plan {
                        conv: conv.clone(),
                        text,
                        quote,
                        at: at.0,
                    }
                }));
                false
            }
            Some(Choice::Cancel) => false,
            None => !closed,
        }
    }
}

fn when(at: i64) -> String {
    Local
        .timestamp_millis_opt(at)
        .single()
        .map_or_else(String::new, |d| d.format("%H:%M %d/%m/%Y").to_string())
}

pub(crate) fn status(state: &State, p: &Planned) -> String {
    let left = state
        .group_admin()
        .info(&p.conv)
        .is_some_and(|i| i.removed || i.disbanded);
    if p.state == PlanState::CannotSend && left {
        return t("writing.left_group").to_owned();
    }
    let key = match p.state {
        PlanState::Waiting => return tf("writing.goes_at", &[("time", &when(p.at))]),
        PlanState::Missed => "writing.missed",
        PlanState::NoLongerEncrypted => "writing.not_encrypted",
        PlanState::TimerChanged => "writing.timer_changed",
        PlanState::CannotSend => "writing.cannot_send",
        PlanState::QuoteRecalled => "writing.quote_recalled",
        PlanState::Going => "writing.going",
        PlanState::NotSaved => "writing.not_saved",
        PlanState::Unsure => "writing.unsure",
        PlanState::Unchecked => "writing.unchecked",
        PlanState::QuoteUnknown => "writing.quote_unknown",
        PlanState::EncryptionChanged => "writing.encryption_changed",
        PlanState::Moved => "writing.moved",
    };
    tf(key, &[("time", &when(p.at))])
}

/// The planned messages the list shows: none of a hidden chat.
pub(crate) fn listed(state: &State) -> impl Iterator<Item = &Planned> {
    state
        .writing()
        .planned
        .iter()
        .filter(|p| !state.is_hidden(&p.conv))
}

/// The list of everything planned. `Some(id)` in the result: pick another time for it.
pub(crate) fn planned(ctx: &Context, state: &State, out: &mut Vec<Done>) -> (bool, Option<u64>) {
    let mut reschedule = None;
    let mut all: Vec<&Planned> = listed(state).collect();
    all.sort_by_key(|p| p.at);
    let (footer, closed) = modal::show_form(
        ctx,
        "zalor-planned",
        t("writing.planned_title"),
        WIDTH,
        true,
        out,
        |ui, out| {
            crate::components::dialog::body(ui, |ui| {
                ui.add(egui::Label::new(t("writing.later_explains")).wrap());
                if state.writing_failed() {
                    note::error(ui, t("writing.err_not_saved"));
                }
                if all.is_empty() {
                    note::muted(ui, t("writing.nothing_planned"));
                }
                for p in &all {
                    ui.separator();
                    let name = state.conversation(&p.conv).map_or("", |c| c.name.as_str());
                    ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate());
                    let text: String = p.text.text.chars().take(200).collect();
                    ui.add(egui::Label::new(text).wrap());
                    // "Stopped" only once it is on disk.
                    let stopped = !matches!(p.state, PlanState::Waiting | PlanState::Going);
                    let line = if stopped && !state.writing_on_disk() {
                        t("writing.saving").to_owned()
                    } else {
                        status(state, p)
                    };
                    ui.add(egui::Label::new(egui::RichText::new(line).small()).wrap());
                    ui.horizontal_wrapped(|ui| {
                        if p.state != PlanState::CannotSend
                            && p.state != PlanState::Going
                            && p.state != PlanState::NoLongerEncrypted
                            && Button::secondary(t("writing.send_now")).show(ui).clicked()
                        {
                            out.push(Done::Op(WritingOp::SendPlanNow(p.id)));
                        }
                        if p.state != PlanState::Going
                            && Button::secondary(t("writing.new_time")).show(ui).clicked()
                        {
                            reschedule = Some(p.id);
                        }
                        if Button::danger(t("writing.cancel_plan")).show(ui).clicked() {
                            out.push(Done::Op(WritingOp::CancelPlan(p.id)));
                        }
                    });
                }
            });
        },
        |ui, _| Footer::new(t("common.close")).without_cancel().show(ui),
    );
    (
        !closed && footer.is_none() && reschedule.is_none(),
        reschedule,
    )
}

/// The own quick messages on this device: search, folders, edit, export and import.
#[derive(Default)]
pub(crate) struct Library {
    search: String,
    /// The folder shown; `None`: all.
    folder: Option<String>,
    form: Option<LocalQuick>,
    /// The text of a file being imported.
    import: Option<String>,
    note: Option<&'static str>,
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    picking: Option<std::sync::mpsc::Receiver<Option<String>>>,
}

impl Library {
    /// `false` closes the window. `current` is the text of the input, to start a new one from.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        state: &State,
        current: &str,
        out: &mut Vec<Done>,
    ) -> bool {
        self.poll(ctx);
        let items = &state.writing().quick;
        let mut close = false;
        let mut state_of = (self, out);
        let (footer, closed) = modal::show_form(
            ctx,
            "zalor-library",
            t("writing.library_title"),
            WIDTH,
            true,
            &mut state_of,
            |ui, (this, out)| {
                crate::components::dialog::body(ui, |ui| {
                    if this.form.is_some() {
                        this.edit(ui, out);
                    } else if this.import.is_some() {
                        this.importing(ui, out);
                    } else {
                        close |= this.list(ui, items, current, out);
                    }
                });
            },
            |ui, _| Footer::new(t("common.close")).without_cancel().show(ui),
        );
        !(close || closed || footer.is_some())
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        items: &[LocalQuick],
        current: &str,
        out: &mut Vec<Done>,
    ) -> bool {
        let mut picked = false;
        ui.add(egui::Label::new(t("writing.library_explains")).wrap());
        TextField::search("writing-library-search", &mut self.search)
            .style(FieldStyle::Filled)
            .hint(t("writing.search_quick"))
            .show(ui);
        let mut folders: Vec<&str> = items
            .iter()
            .map(|q| q.folder.as_str())
            .filter(|f| !f.is_empty())
            .collect();
        folders.sort_unstable();
        folders.dedup();
        if !folders.is_empty() {
            let mut tabs = vec![(0, t("writing.all_folders"))];
            tabs.extend(folders.iter().enumerate().map(|(n, f)| (n + 1, *f)));
            let mut at = self
                .folder
                .as_ref()
                .and_then(|f| folders.iter().position(|x| x == f))
                .map_or(0, |n| n + 1);
            if tabs::show_wrapped(ui, "writing-folders", &tabs, &mut at) {
                self.folder = at.checked_sub(1).map(|n| folders[n].to_owned());
            }
        }
        ui.horizontal_wrapped(|ui| {
            if Button::primary(t("writing.new_quick")).show(ui).clicked() {
                self.form = Some(LocalQuick {
                    folder: self.folder.clone().unwrap_or_default(),
                    text: current.to_owned(),
                    ..LocalQuick::default()
                });
            }
            if Button::secondary(t("writing.export")).show(ui).clicked() {
                self.export(ui.ctx(), items);
            }
            if Button::secondary(t("writing.import")).show(ui).clicked() {
                self.import = Some(String::new());
                self.note = None;
            }
        });
        if let Some(key) = self.note {
            say(ui, key);
        }
        let query = zalor_model::text::fold_vietnamese(self.search.trim());
        let matches = |q: &&LocalQuick| {
            self.folder.as_ref().is_none_or(|f| *f == q.folder)
                && zalor_model::text::fold_vietnamese(&format!(
                    "{} {} {}",
                    q.keyword, q.folder, q.text
                ))
                .contains(&query)
        };
        let mut edit = None;
        for q in items.iter().filter(matches) {
            let title = format!("/{}", q.keyword);
            let first = q.text.lines().next().unwrap_or_default();
            let row = ListRow::new(Id::unique(("writing-quick", q.id)), &title).subtitle(first);
            let row = row.show_with(ui, |ui| {
                if Button::text(t("writing.edit")).show(ui).clicked() {
                    edit = Some(q.clone());
                }
            });
            if row.clicked() {
                out.push(Done::Insert(q.text.clone()));
                picked = true;
            }
        }
        if items.is_empty() {
            note::muted(ui, t("writing.no_quick"));
        }
        if edit.is_some() {
            self.form = edit;
        }
        picked
    }

    fn edit(&mut self, ui: &mut Ui, out: &mut Vec<Done>) {
        let Some(form) = &mut self.form else {
            return;
        };
        ui.label(t("writing.keyword"));
        TextField::new("writing-keyword", &mut form.keyword)
            .name(t("writing.keyword"))
            .char_limit(20)
            .show(ui);
        ui.label(t("writing.folder"));
        TextField::new("writing-folder", &mut form.folder)
            .name(t("writing.folder"))
            .char_limit(60)
            .show(ui);
        ui.label(t("writing.text"));
        TextArea::new("writing-text", t("writing.text"), &mut form.text)
            .rows(4)
            .char_limit(MAX_TEXT)
            .show(ui);
        ui.add(egui::Label::new(t("writing.placeholders")).wrap());
        let mut done = false;
        ui.horizontal_wrapped(|ui| {
            let ready = !zalor_model::quick::clean_keyword(&form.keyword).is_empty()
                && !form.text.trim().is_empty();
            if ui
                .add_enabled_ui(ready, |ui| Button::primary(t("writing.save")).show(ui))
                .inner
                .clicked()
            {
                out.push(Done::Op(WritingOp::PutQuick(form.clone())));
                done = true;
            }
            if Button::secondary(t("common.cancel")).show(ui).clicked() {
                done = true;
            }
            if form.id != 0 && Button::danger(t("writing.delete")).show(ui).clicked() {
                out.push(Done::Op(WritingOp::DeleteQuick(form.id)));
                done = true;
            }
        });
        if done {
            self.form = None;
        }
    }

    fn importing(&mut self, ui: &mut Ui, out: &mut Vec<Done>) {
        let Some(text) = &mut self.import else {
            return;
        };
        ui.add(egui::Label::new(t("writing.import_explains")).wrap());
        TextArea::new("writing-import", t("writing.import"), text)
            .rows(5)
            .show(ui);
        let mut done = false;
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        let mut open = false;
        ui.horizontal_wrapped(|ui| {
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            {
                open = Button::secondary(t("writing.open_file")).show(ui).clicked();
            }
            if Button::primary(t("writing.import")).show(ui).clicked() {
                match library::import(text) {
                    Some(items) => {
                        out.push(Done::Op(WritingOp::ImportQuick(items)));
                        self.note = Some("writing.imported");
                        done = true;
                    }
                    None => self.note = Some("writing.import_failed"),
                }
            }
            if Button::secondary(t("common.cancel")).show(ui).clicked() {
                done = true;
                self.note = None;
            }
        });
        if let Some(key) = self.note {
            say(ui, key);
        }
        if done {
            self.import = None;
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        if open {
            self.open_file(ui.ctx());
        }
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    fn export(&mut self, ctx: &Context, items: &[LocalQuick]) {
        ctx.copy_text(library::export(items));
        self.note = Some("writing.export_copied");
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    #[expect(clippy::unused_self, reason = "the desktop reads a picked file here")]
    fn poll(&mut self, _: &Context) {}

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    #[expect(clippy::unused_self, reason = "the web and Android note the copy")]
    fn export(&mut self, ctx: &Context, items: &[LocalQuick]) {
        let text = library::export(items);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new().set_file_name("zalor-quick-messages.json");
            if let Some(path) = dialog.save_file() {
                if let Err(e) = std::fs::write(path, text) {
                    log::warn!("cannot export the quick messages: {e}");
                }
                ctx.request_repaint();
            }
        });
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn open_file(&mut self, ctx: &Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let text = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
                .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= library::MAX_FILE as u64))
                .and_then(|p| std::fs::read_to_string(p).ok());
            let _ = tx.send(text);
            ctx.request_repaint();
        });
        self.picking = Some(rx);
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn poll(&mut self, _: &Context) {
        if let Some(rx) = &self.picking
            && let Ok(text) = rx.try_recv()
        {
            self.picking = None;
            if let (Some(import), Some(text)) = (&mut self.import, text) {
                *import = text;
            }
        }
    }
}

/// Checking in this chat, and the person's own words.
pub(crate) fn spelling(ctx: &Context, state: &State, conv: &ConvId, out: &mut Vec<Done>) -> bool {
    let writing = state.writing();
    let (footer, closed) = modal::show_form(
        ctx,
        "zalor-spelling",
        t("writing.spelling_title"),
        WIDTH,
        true,
        out,
        |ui, out| {
            crate::components::dialog::body(ui, |ui| {
                let on = !writing.spell_off.contains(conv);
                let check = Switch::new(Id::unique("writing-check-here"), on);
                if check
                    .show_row(
                        ui,
                        t("writing.check_here"),
                        Some(t(
                            if cfg!(any(
                                target_arch = "wasm32",
                                target_os = "android",
                                target_os = "windows"
                            )) {
                                // No system dictionary to read there.
                                "writing.set_spellcheck_hint_vi"
                            } else {
                                "writing.set_spellcheck_hint"
                            },
                        )),
                    )
                    .clicked()
                {
                    out.push(Done::Op(WritingOp::SpellOff(conv.clone(), on)));
                }
                ui.add_space(space::M);
                ui.label(egui::RichText::new(t("writing.own_words")).strong());
                if writing.words.is_empty() {
                    note::muted(ui, t("writing.no_words"));
                }
                for word in &writing.words {
                    ListRow::new(Id::unique(("writing-word", word)), word)
                        .passive()
                        .show_with(ui, |ui| {
                            if Button::text(t("common.remove")).show(ui).clicked() {
                                out.push(Done::Op(WritingOp::RemoveWord(word.clone())));
                            }
                        });
                }
            });
        },
        |ui, _| Footer::new(t("common.close")).without_cancel().show(ui),
    );
    !closed && footer.is_none()
}

fn say(ui: &mut Ui, key: &'static str) {
    if key == "writing.import_failed" {
        note::error(ui, t(key));
    } else {
        note::muted(ui, t(key));
    }
}

/// The question before `@All` in a large group.
pub(crate) fn ask_mention_all(ctx: &Context, members: u32) -> Option<bool> {
    let (choice, ()) = ConfirmDialog::new(
        "zalor-ask-all",
        t("writing.ask_all_title"),
        t("outbox.send"),
    )
    .show(ctx, |ui| {
        let text = tf("writing.ask_all", &[("n", &members.to_string())]);
        ui.add(egui::Label::new(text).wrap());
    });
    choice.map(|c| c == Choice::Confirm)
}
