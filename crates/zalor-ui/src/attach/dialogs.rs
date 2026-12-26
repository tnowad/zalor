//! The attachment dialogs: contact picker, bank accounts and the screenshot region selection
//! with drawing tools.

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, Footer};
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::radio::Radio;
use crate::components::scroll::finger_scroll;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::input_mode;
use crate::tokens::pad;
use crate::tokens::space;
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, vec2};
use zalor_model::{BankCard, State, UserId};

use super::annotate::{self, Mark, Tool};
use super::capture::{self, PixelRect};
use super::pick::MAX_PER_SEND;
use super::store::{Prefs, SavedAccount};
use crate::{modal, theme};

// ---- contact picker ---------------------------------------------------------------------------

/// "Share contact": pick up to [`MAX_PER_SEND`] friends; each becomes its own card (Zalo PC
/// `max_mem = 9`).
#[derive(Default)]
pub struct ContactPicker {
    /// The phone's contacts were asked for.
    #[cfg(any(target_os = "android", test))]
    from_phone: bool,
    query: String,
    selected: Vec<UserId>,
}

pub enum ContactOutcome {
    Open,
    Cancel,
    Send(Vec<UserId>),
    /// A contact of the phone instead, typed into the message.
    #[cfg(any(target_os = "android", test))]
    FromPhone,
}

impl ContactPicker {
    pub fn show(&mut self, ctx: &Context, state: &State) -> ContactOutcome {
        let me = state.account().map(|a| a.user_id.clone());
        let mut people: Vec<_> = state
            .profiles()
            .filter(|p| Some(&p.user_id) != me.as_ref() && !p.display_name.is_empty())
            .collect();
        people.sort_by_cached_key(|p| zalor_model::text::sort_key(&p.display_name));
        let (send, closed) = modal::show_form(
            ctx,
            "zalor-share-contact",
            t("attach.share_contact_title"),
            420.0,
            true,
            self,
            |ui, this| {
                ui.add_space(space::M);
                crate::picker::search_field(ui, &mut this.query, t("common.search_friends"));
                #[cfg(any(target_os = "android", test))]
                // The picked contact goes to the app window's box, which a bubble is not.
                if crate::shell::phone::available()
                    && !crate::host::on_surface(ui.ctx())
                    && crate::components::button::Button::text(t("phone.from_contacts"))
                        .show(ui)
                        .clicked()
                {
                    this.from_phone = true;
                }
                let q = this.query.to_lowercase();
                let scrolled = egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for p in people
                            .iter()
                            .filter(|p| q.is_empty() || p.display_name.to_lowercase().contains(&q))
                        {
                            let on = this.selected.contains(&p.user_id);
                            let full = this.selected.len() >= MAX_PER_SEND && !on;
                            ui.horizontal(|ui| {
                                ui.add_space(space::XL);
                                let id = egui::Id::unique(("share-contact", &p.user_id));
                                let r = Checkbox::new(id, on, &p.display_name)
                                    .enabled(!full)
                                    .show(ui);
                                if r.clicked() {
                                    if on {
                                        this.selected.retain(|u| u != &p.user_id);
                                    } else {
                                        this.selected.push(p.user_id.clone());
                                    }
                                }
                            });
                        }
                        if people.is_empty() {
                            EmptyState::new(t("attach.no_friends")).show(ui);
                        }
                    });
                finger_scroll(ui, &scrolled);
            },
            |ui, this| {
                let label = tf("attach.send_n", &[("n", &this.selected.len().to_string())]);
                Footer::new(&label)
                    .without_cancel()
                    .enabled(!this.selected.is_empty())
                    .show(ui)
                    .is_some()
            },
        );
        #[cfg(any(target_os = "android", test))]
        if std::mem::take(&mut self.from_phone) {
            return ContactOutcome::FromPhone;
        }
        if send {
            ContactOutcome::Send(std::mem::take(&mut self.selected))
        } else if closed {
            ContactOutcome::Cancel
        } else {
            ContactOutcome::Open
        }
    }
}

// ---- bank accounts ----------------------------------------------------------------------------

/// "Send bank account": saved accounts (local file) and a form to add one.
#[derive(Default)]
pub struct BankDialog {
    chosen: Option<usize>,
    form: SavedAccount,
    bank_query: String,
    error: Option<String>,
    /// The form holds this saved account, to be changed.
    editing: Option<usize>,
    /// This saved account's deletion waits for the confirmation.
    deleting: Option<usize>,
}

pub enum BankOutcome {
    Open,
    Cancel,
    Send(BankCard),
    Save(SavedAccount),
    Delete(usize),
    Update(usize, SavedAccount),
    MakeDefault(usize),
}

/// The official form's rules: number `[A-Za-z0-9]{1,19}`, holder 5-50 of `[A-Z0-9 ]`.
pub fn check_account(a: &SavedAccount) -> Result<(), &'static str> {
    if a.bin.trim().is_empty() {
        return Err(t("attach.err_bank"));
    }
    let n = &a.account_number;
    if n.is_empty() || n.len() > 19 || !n.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(t("attach.err_account_number"));
    }
    let h = a.holder.trim();
    if !(5..=50).contains(&h.chars().count()) {
        return Err(t("attach.err_holder"));
    }
    Ok(())
}

impl BankDialog {
    pub fn show(&mut self, ctx: &Context, state: &State, saved: &[SavedAccount]) -> BankOutcome {
        let mut outcome = None;
        if self.chosen.is_none() {
            self.chosen = saved.iter().position(|a| a.is_default);
        }
        let (send, closed) = modal::show_form(
            ctx,
            "zalor-bank-card",
            t("attach.send_bank_title"),
            440.0,
            true,
            self,
            |ui, this| {
                ui.add_space(space::M);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                    .show(ui, |ui| {
                        if saved.is_empty() {
                            ui.label(t("attach.no_accounts"));
                        }
                        outcome = this.accounts(ui, saved);
                        ui.separator();
                        let title = if this.editing.is_some() {
                            t("attach.edit_account")
                        } else {
                            t("attach.add_account")
                        };
                        ui.label(egui::RichText::new(title).strong());
                        this.bank_picker(ui, state);
                        ui.label(t("attach.account_number"));
                        // Enter here saves the account being typed. It must not reach the footer,
                        // which sends the chosen card.
                        let number =
                            TextField::new("bank-account-number", &mut this.form.account_number)
                                .name(t("attach.account_number"))
                                // Letters are allowed (`check_account`).
                                .kind(crate::keyboard::Kind::Code)
                                .show(ui);
                        ui.label(t("attach.account_holder"));
                        let holder = TextField::new("bank-account-holder", &mut this.form.holder)
                            .name(t("attach.account_holder"))
                            .show(ui);
                        let entered = crate::components::text_field::entered(ui, &number)
                            || crate::components::text_field::entered(ui, &holder);
                        if holder.changed() {
                            // The official form upper-cases as you type.
                            this.form.holder = this.form.holder.to_uppercase();
                        }
                        if let Some(e) = &this.error {
                            crate::components::note::error(ui, e);
                        }
                        ui.horizontal(|ui| {
                            let save = if this.editing.is_some() {
                                t("attach.save_change")
                            } else {
                                t("attach.save_account")
                            };
                            if Button::secondary(save).show(ui).clicked() || entered {
                                outcome = this.submit();
                            }
                            if this.editing.is_some()
                                && Button::secondary(t("common.cancel")).show(ui).clicked()
                            {
                                this.editing = None;
                                this.form = SavedAccount::default();
                                this.error = None;
                            }
                        });
                    });
            },
            |ui, this| {
                Footer::new(t("common.send"))
                    .without_cancel()
                    .enabled(this.chosen.is_some_and(|i| i < saved.len()))
                    .show(ui)
                    .is_some()
            },
        );
        if send && let Some(a) = self.chosen.and_then(|i| saved.get(i)) {
            outcome = Some(BankOutcome::Send(a.card()));
        }
        match outcome {
            Some(o) => o,
            None if closed => BankOutcome::Cancel,
            None => BankOutcome::Open,
        }
    }

    /// The saved accounts with their edit, default and delete actions.
    fn accounts(&mut self, ui: &mut Ui, saved: &[SavedAccount]) -> Option<BankOutcome> {
        let mut outcome = None;
        for (i, a) in saved.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                let text = format!("{} · {} · {}", a.bank_name, a.account_number, a.holder);
                let id = egui::Id::unique(("bank-account", i));
                if Radio::new(id, self.chosen == Some(i), &text)
                    .show(ui)
                    .clicked()
                {
                    self.chosen = Some(i);
                }
                if a.is_default {
                    crate::components::note::muted(ui, t("attach.default_account"));
                } else if Button::text(t("attach.make_default")).show(ui).clicked() {
                    outcome = Some(BankOutcome::MakeDefault(i));
                }
                if Button::text(t("attach.edit")).show(ui).clicked() {
                    self.editing = Some(i);
                    self.form = a.clone();
                    self.error = None;
                }
                if Button::text(t("common.delete")).show(ui).clicked() {
                    self.deleting = Some(i);
                }
            });
            if self.deleting != Some(i) {
                continue;
            }
            if !Prefs::may_delete(saved, i) {
                ui.label(t("attach.cannot_delete_default"));
                continue;
            }
            ui.label(tf(
                "attach.delete_account_confirm",
                &[("number", &a.account_number)],
            ));
            ui.horizontal(|ui| {
                if Button::danger(t("common.delete")).show(ui).clicked() {
                    outcome = Some(BankOutcome::Delete(i));
                    self.chosen = None;
                    self.deleting = None;
                    // The list shifts: an edit in progress would land on another account.
                    self.editing = None;
                    self.form = SavedAccount::default();
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    self.deleting = None;
                }
            });
        }
        outcome
    }

    /// Checks the form; a new account, or the change of the one being edited.
    fn submit(&mut self) -> Option<BankOutcome> {
        if let Err(e) = check_account(&self.form) {
            self.error = Some(e.into());
            return None;
        }
        let mut a = std::mem::take(&mut self.form);
        let holder = a.holder.trim().to_owned();
        a.holder = holder;
        self.error = None;
        Some(match self.editing.take() {
            Some(i) => BankOutcome::Update(i, a),
            None => BankOutcome::Save(a),
        })
    }

    fn bank_picker(&mut self, ui: &mut Ui, state: &State) {
        let banks = state.banks();
        if banks.is_empty() {
            ui.label(t("attach.bank_bin"));
            TextField::new("bank-bin", &mut self.form.bin)
                .name(t("attach.bank_bin"))
                .kind(crate::keyboard::Kind::Number)
                .show(ui)
                .on_hover_text(t("attach.bank_loading"));
            ui.label(t("attach.bank_name"));
            TextField::new("bank-name", &mut self.form.bank_name)
                .name(t("attach.bank_name"))
                .show(ui);
            return;
        }
        let current = if self.form.bank_name.is_empty() {
            t("attach.choose_bank").to_owned()
        } else {
            self.form.bank_name.clone()
        };
        // Not a `Dropdown`: the list is long and has a search of its own.
        crate::components::touch_rows(ui);
        egui::ComboBox::from_id_salt("zalor-bank-list")
            .selected_text(current)
            .width(300.0_f32.min(ui.available_width()))
            .height(300.0)
            // A tap on the search field is not a choice; a row closes the list itself.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                TextField::search("bank-search", &mut self.bank_query).show(ui);
                let q = self.bank_query.to_lowercase();
                for b in banks.iter().filter(|b| {
                    q.is_empty()
                        || b.short_name.to_lowercase().contains(&q)
                        || b.name.to_lowercase().contains(&q)
                        || b.bin.contains(&q)
                }) {
                    let label = if b.name.is_empty() || b.name == b.short_name {
                        b.short_name.clone()
                    } else {
                        format!("{} ({})", b.short_name, b.name)
                    };
                    let id = egui::Id::unique(("bank", &b.bin, &label));
                    let row = ListRow::new(id, &label).selected(self.form.bin == b.bin);
                    if row.show(ui).clicked() {
                        self.form.bin.clone_from(&b.bin);
                        self.form.bank_name = if b.short_name.is_empty() {
                            b.name.clone()
                        } else {
                            b.short_name.clone()
                        };
                        ui.close();
                    }
                }
            });
    }
}

// ---- screenshot crop --------------------------------------------------------------------------

/// The captured screen, shown for region selection.
pub struct CropDialog {
    pub image: image::RgbaImage,
    texture: Option<TextureHandle>,
    /// Drag start and end as fractions of the image.
    drag: Option<((f32, f32), (f32, f32))>,
    tool: Tool,
    marks: Vec<Mark>,
}

pub enum CropOutcome {
    Open,
    Cancel,
    Retake,
    /// PNG bytes and their dimensions.
    Send(Vec<u8>, (u32, u32)),
    Failed(String),
}

/// The least height the capture is drawn at.
const MIN_CROP_PREVIEW: f32 = 80.0;

/// Largest side of the preview texture (GPU limits; the crop uses the full image).
const PREVIEW_MAX: u32 = 4096;

impl CropDialog {
    pub fn new(image: image::RgbaImage) -> Self {
        Self {
            image,
            texture: None,
            drag: None,
            tool: Tool::default(),
            marks: Vec::new(),
        }
    }

    fn selection(&self) -> Option<PixelRect> {
        let (a, b) = self.drag?;
        capture::selection(a, b, self.image.dimensions())
    }

    /// The hint and the drawing tools over the capture.
    fn crop_tools(&mut self, ui: &mut Ui) {
        ui.label(t("attach.drag_region"));
        ui.horizontal_wrapped(|ui| {
            for (tool, key) in [
                (Tool::Select, "attach.tool_select"),
                (Tool::Pen, "attach.tool_pen"),
                (Tool::Box, "attach.tool_box"),
                (Tool::Arrow, "attach.tool_arrow"),
            ] {
                let id = egui::Id::unique(("screenshot-tool", key));
                if Radio::new(id, self.tool == tool, t(key)).show(ui).clicked() {
                    self.tool = tool;
                }
            }
            if Button::secondary(t("attach.undo_mark"))
                .enabled(!self.marks.is_empty())
                .show(ui)
                .clicked()
            {
                self.marks.pop();
            }
            self.copy_text_button(ui);
        });
    }

    /// "Copy text": of the selected part, else of the whole capture.
    fn copy_text_button(&self, ui: &mut Ui) {
        if crate::ocr::engine(ui.ctx()).is_none() {
            return;
        }
        if Button::secondary(t("ocr.copy_text")).show(ui).clicked() {
            let picture = match self.selection() {
                Some(r) => {
                    image::imageops::crop_imm(&self.image, r.x, r.y, r.width, r.height).to_image()
                }
                None => self.image.clone(),
            };
            crate::ocr::dialog::open(ui.ctx(), move || vec![picture]);
        }
    }

    /// The capture at `size`, with what is drawn on it and the selection.
    fn crop_preview(&mut self, ui: &mut Ui, texture_id: egui::TextureId, size: Vec2) {
        let (rect, response) = ui.allocate_exact_size(size, Sense::DRAG);
        ui.painter().image(
            texture_id,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            crate::tokens::overlay::UNTINTED,
        );
        let frac = |p: Pos2| {
            (
                (p.x - rect.min.x) / rect.width(),
                (p.y - rect.min.y) / rect.height(),
            )
        };
        if response.drag_started()
            && let Some(p) = response.interact_pointer_pos()
        {
            match Mark::start(self.tool, frac(p)) {
                Some(mark) => self.marks.push(mark),
                None => self.drag = Some((frac(p), frac(p))),
            }
        }
        if response.dragged()
            && let Some(p) = response.interact_pointer_pos()
        {
            if self.tool == Tool::Select {
                if let Some((a, _)) = self.drag {
                    self.drag = Some((a, frac(p)));
                }
            } else if let Some(mark) = self.marks.last_mut() {
                mark.drag_to(frac(p));
            }
        }
        let [red, green, blue, _] = annotate::COLOR.0;
        let stroke = Stroke::new(3.0, Color32::from_rgb(red, green, blue));
        for mark in &self.marks {
            for (a, b) in mark.segments(rect.width(), rect.height()) {
                ui.painter().line_segment(
                    [rect.min + vec2(a.0, a.1), rect.min + vec2(b.0, b.1)],
                    stroke,
                );
            }
        }
        if let Some(sel) = self.drag.filter(|_| self.selection().is_some()) {
            let at = |f: (f32, f32)| rect.min + Vec2::new(f.0 * rect.width(), f.1 * rect.height());
            let r = Rect::from_two_pos(at(sel.0), at(sel.1)).intersect(rect);
            let shade = crate::tokens::overlay::SHADE;
            for part in [
                Rect::from_min_max(rect.min, Pos2::new(rect.max.x, r.min.y)),
                Rect::from_min_max(Pos2::new(rect.min.x, r.max.y), rect.max),
                Rect::from_min_max(Pos2::new(rect.min.x, r.min.y), Pos2::new(r.min.x, r.max.y)),
                Rect::from_min_max(Pos2::new(r.max.x, r.min.y), Pos2::new(rect.max.x, r.max.y)),
            ] {
                ui.painter().rect_filled(part, 0.0, shade);
            }
            ui.painter().rect_stroke(
                r,
                0.0,
                Stroke::new(2.0, theme::palette(ui).primary),
                egui::StrokeKind::Outside,
            );
        }
    }

    pub fn show(&mut self, ctx: &Context, hide_window: &mut bool) -> CropOutcome {
        let screen = ctx.content_rect().size();
        // Fit here too, so the preview is sized from the card the window can actually hold.
        let width = modal::fit_width((screen.x * 0.9).clamp(320.0, 1600.0), screen.x);
        if self.texture.is_none() {
            let preview = if self.image.width().max(self.image.height()) > PREVIEW_MAX {
                image::imageops::thumbnail(&self.image, PREVIEW_MAX, PREVIEW_MAX)
            } else {
                self.image.clone()
            };
            let size = [preview.width() as usize, preview.height() as usize];
            self.texture = crate::texture::load(
                ctx,
                "zalor-screenshot",
                egui::ColorImage::from_rgba_unmultiplied(size, preview.as_raw()),
                egui::TextureOptions::LINEAR,
            );
        }
        let Some(texture_id) = self.texture.as_ref().map(TextureHandle::id) else {
            return CropOutcome::Failed(t("attach.err_capture_empty").into());
        };
        let (w, h) = self.image.dimensions();
        let mut outcome = CropOutcome::Open;
        let selected = self.selection();
        let mut confirm = None;
        let mut other = None;
        let ((), closed) = modal::show_pinned(
            ctx,
            "zalor-screenshot",
            t("composer.screenshot"),
            width,
            true,
            |ui, room| {
                let top = ui.cursor().min.y;
                ui.add_space(space::M);
                let inner = (width - 32.0).max(64.0);
                // Inset and wrapped like a Frame so the hint stays inside a narrow card.
                let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(pad::XL, 0));
                frame.show(ui, |ui| {
                    ui.set_width(inner);
                    // Pixel sizes are far below f32's exact-integer range.
                    #[expect(clippy::cast_precision_loss)]
                    let aspect = h as f32 / w.max(1) as f32;
                    if modal::is_low(room, inner) {
                        // On a phone held sideways: the capture beside the tools.
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(modal::side_column(inner));
                                self.crop_tools(ui);
                                hide_window_box(ui, hide_window);
                            });
                            let max = vec2(ui.available_width(), room - space::M);
                            self.crop_preview(ui, texture_id, fit(max, aspect));
                        });
                    } else {
                        self.crop_tools(ui);
                        // The preview takes the card's width and the height the hint, the tools
                        // and the box under it leave.
                        let below =
                            input_mode::target(ui.ctx(), ui.spacing().interact_size.y) + space::M;
                        let left = room - (ui.cursor().min.y - top) - below;
                        let tallest = left
                            .min((screen.y * 0.7).min(screen.y - 240.0))
                            .max(MIN_CROP_PREVIEW);
                        self.crop_preview(ui, texture_id, fit(vec2(inner, tallest), aspect));
                        // On its own row: beside the buttons it made the card wider than a
                        // narrow window.
                        hide_window_box(ui, hide_window);
                    }
                });
            },
            |ui| {
                let more = [t("attach.send_whole"), t("attach.retake")];
                (confirm, other) = Footer::new(t("attach.send_selection"))
                    .enabled(selected.is_some())
                    .without_cancel()
                    .more(&more)
                    .show_more(ui);
            },
        );
        let marked = || annotate::apply(&self.image, &self.marks);
        if confirm == Some(Choice::Confirm) {
            outcome = encode(&marked(), self.selection());
        }
        match other {
            Some(0) => outcome = encode(&marked(), None),
            Some(_) => outcome = CropOutcome::Retake,
            None => {}
        }
        // The footer was drawn with the selection of before this pass's drag.
        if self.selection().is_some() != selected.is_some() {
            ctx.request_repaint();
        }
        if closed && matches!(outcome, CropOutcome::Open) {
            CropOutcome::Cancel
        } else {
            outcome
        }
    }
}

/// The largest size of `aspect` (height over width) inside `max`.
fn fit(max: Vec2, aspect: f32) -> Vec2 {
    if max.x * aspect > max.y {
        vec2(max.y / aspect.max(f32::EPSILON), max.y)
    } else {
        vec2(max.x, max.x * aspect)
    }
}

fn hide_window_box(ui: &mut Ui, hide_window: &mut bool) {
    let id = egui::Id::unique("capture-hide-window");
    let text = t("attach.hide_while_capturing");
    if Checkbox::new(id, *hide_window, text).show(ui).clicked() {
        *hide_window = !*hide_window;
    }
}

fn encode(img: &image::RgbaImage, sel: Option<PixelRect>) -> CropOutcome {
    // A selection under one pixel is a click, not a crop: keep the dialog open.
    if sel.is_some_and(|r| r.width == 0 || r.height == 0) {
        return CropOutcome::Open;
    }
    let dims = sel.map_or(img.dimensions(), |r| (r.width, r.height));
    match capture::crop_png(img, sel) {
        Ok(png) => CropOutcome::Send(png, dims),
        Err(e) => CropOutcome::Failed(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_rules() {
        let mut a = SavedAccount {
            bin: "970436".into(),
            bank_name: "VCB".into(),
            account_number: "0011001234567".into(),
            holder: "NGUYEN VAN A".into(),
            is_default: false,
        };
        assert!(check_account(&a).is_ok());
        a.account_number = "12-34".into();
        assert!(check_account(&a).is_err());
        a.account_number = "1".repeat(20);
        assert!(check_account(&a).is_err());
        a.account_number = "123".into();
        a.holder = "AN".into();
        assert!(check_account(&a).is_err());
        a.holder = "NGUYEN AN".into();
        a.bin.clear();
        assert!(check_account(&a).is_err());
    }

    #[test]
    fn a_selection_under_one_pixel_is_ignored() {
        let img = image::RgbaImage::new(10, 10);
        for (w, h) in [(0, 5), (5, 0), (0, 0)] {
            let rect = PixelRect {
                x: 1,
                y: 1,
                width: w,
                height: h,
            };
            assert!(matches!(encode(&img, Some(rect)), CropOutcome::Open));
        }
        assert!(matches!(encode(&img, None), CropOutcome::Send(_, (10, 10))));
        // An empty screenshot is an error, not an empty PNG.
        let empty = image::RgbaImage::new(0, 0);
        assert!(matches!(encode(&empty, None), CropOutcome::Failed(_)));
    }

    #[test]
    fn a_tap_on_the_bank_search_keeps_the_bank_list_open() {
        let mut state = crate::responsive_tests::signed_in_state();
        state.apply(zalor_model::ClientEvent::Attach(
            zalor_model::attach::AttachEvent::BanksLoaded(vec![zalor_model::attach::Bank {
                bin: "970436".into(),
                short_name: "Vietcombank".into(),
                name: "Vietcombank".into(),
                logo_url: None,
            }]),
        ));
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut dialog = BankDialog::default();
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                dialog.show(ui.ctx(), &state, &[]);
            });
            out.textures_delta.clear();
            painted(&out).1
        };
        let find = |texts: &[(String, Rect)], want: &str| {
            texts
                .iter()
                .find(|(t, _)| t == want)
                .map(|(_, r)| r.center())
        };
        let mut tap = |at: Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(at), button(true)]);
            frame(vec![button(false)]);
            frame(Vec::new());
            frame(Vec::new())
        };
        let texts = tap(Pos2::ZERO);
        let combo = find(&texts, crate::i18n::t("attach.choose_bank"));
        let combo = combo.unwrap_or_else(|| panic!("no bank box: {texts:?}"));
        let texts = tap(combo);
        let row = find(&texts, "Vietcombank").expect("the list is open");
        // The search field is the line above the first bank.
        let texts = tap(row - vec2(0.0, 40.0));
        assert!(
            find(&texts, "Vietcombank").is_some(),
            "closed by the search"
        );
        let texts = tap(find(&texts, "Vietcombank").expect("open"));
        assert!(
            find(&texts, "Vietcombank").is_some(),
            "the chosen bank is in the box"
        );
        let at = find(&texts, "Vietcombank").expect("shown");
        assert!((at.y - combo.y).abs() < 4.0, "the list closed: {at:?}");
    }

    /// The fields add an account; the footer sends the chosen one. Enter must not cross over.
    #[test]
    fn enter_while_typing_an_account_never_sends_the_chosen_card() {
        let state = crate::responsive_tests::signed_in_state();
        let saved = [SavedAccount {
            bin: "970436".into(),
            bank_name: "VCB".into(),
            account_number: "0011001234567".into(),
            holder: "NGUYEN VAN A".into(),
            is_default: true,
        }];
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut dialog = BankDialog::default();
        let mut sent = false;
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                sent |= matches!(dialog.show(ui.ctx(), &state, &saved), BankOutcome::Send(_));
            });
            out.textures_delta.clear();
            painted(&out).1
        };
        frame(Vec::new());
        let texts = frame(Vec::new());
        let label = crate::i18n::t("attach.account_number");
        let label = texts.iter().find(|(t, _)| t == label).expect("the label").1;
        let at = egui::pos2(label.left() + 30.0, label.bottom() + 20.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(at), button(true)]);
        frame(vec![button(false)]);
        frame(vec![egui::Event::Text("123".into())]);
        let texts = frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let after = frame(Vec::new());
        assert!(!sent, "Enter sent the saved card");
        // The field had the keyboard: Enter tried to save what was typed.
        assert!(
            [texts, after].iter().flatten().any(|(t, _)| t == "123"),
            "nothing was typed"
        );
        assert!(dialog.error.is_some(), "Enter did not reach the form");
    }

    // ---- the screenshot dialog's layout ----

    fn painted(out: &egui::FullOutput) -> (Vec<Rect>, Vec<(String, Rect)>) {
        fn walk(s: &egui::Shape, rects: &mut Vec<Rect>, texts: &mut Vec<(String, Rect)>) {
            match s {
                egui::Shape::Rect(r) => rects.push(r.rect),
                // A picture: the capture's preview.
                egui::Shape::Mesh(m) => rects.push(m.calc_bounds()),
                egui::Shape::Text(t) => texts.push((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, rects, texts)),
                _ => {}
            }
        }
        let (mut rects, mut texts) = (Vec::new(), Vec::new());
        for c in &out.shapes {
            walk(&c.shape, &mut rects, &mut texts);
        }
        (rects, texts)
    }

    /// Runs the dialog for a few frames and returns the last output.
    fn settle(ctx: &Context, dialog: &mut CropDialog, size: egui::Vec2) -> egui::FullOutput {
        let mut hide = false;
        let mut out = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                let _ = dialog.show(ui.ctx(), &mut hide);
            });
            o.textures_delta.clear();
            out = Some(o);
        }
        out.unwrap()
    }

    fn dialog_ctx() -> Context {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        ctx
    }

    /// The card is sized by its content and never leaves the window: it used to fill the whole
    /// window height (footer at the bottom edge) and, below ~520 pt, to be wider than the window
    /// (the footer's single row of buttons plus the checkbox did not wrap).
    #[test]
    fn the_crop_dialog_fits_the_window() {
        let ctx = dialog_ctx();
        let img = image::RgbaImage::from_pixel(1920, 1080, image::Rgba([20, 20, 20, 255]));
        for size in [vec2(1920.0, 1050.0), vec2(800.0, 600.0), vec2(400.0, 500.0)] {
            let out = settle(&ctx, &mut CropDialog::new(img.clone()), size);
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let (rects, texts) = painted(&out);
            let mut card = Rect::NOTHING;
            for r in rects {
                if r.width() > 150.0 && r != screen {
                    card = card.union(r);
                }
            }
            assert!(
                screen.contains_rect(card),
                "card {card:?} leaves a {size:?} window"
            );
            assert!(
                card.height() < size.y - 24.0,
                "card {card:?} fills a {size:?} window instead of its content"
            );
            for (label, r) in &texts {
                assert!(
                    screen.contains_rect(*r),
                    "{label:?} at {r:?} leaves {size:?}"
                );
            }
            for label in ["Send selection", "Send whole screen", "Retake"] {
                let at = texts
                    .iter()
                    .find(|(t, _)| t == label)
                    .unwrap_or_else(|| panic!("{label:?} not painted at {size:?}"));
                assert!(
                    card.contains_rect(at.1),
                    "{label:?} outside the card at {size:?}"
                );
            }
        }
    }

    /// A drag over the preview still selects a region after the layout change, and the dialog
    /// sends the crop's size.
    #[test]
    fn a_drag_selects_and_send_selection_scales_the_crop() {
        let ctx = dialog_ctx();
        let size = vec2(1920.0, 1050.0);
        let img = image::RgbaImage::from_pixel(400, 200, image::Rgba([0, 0, 0, 255]));
        let mut dialog = CropDialog::new(img);
        let out = settle(&ctx, &mut dialog, size);
        let (rects, texts) = painted(&out);
        // The preview is the wide picture under the hint.
        let preview = rects
            .iter()
            .copied()
            .find(|r| r.width() > 300.0 && r.height() > 150.0 && r.min.y > 100.0)
            .expect("the preview is painted");
        let at = |f: f32| preview.min + preview.size() * f;
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut hide = false;
        let mut outcome = None;
        let input = |events| egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut run = |events| {
            let mut o = ctx.run_ui(input(events), |ui| {
                outcome = Some(dialog.show(ui.ctx(), &mut hide));
            });
            o.textures_delta.clear();
            o
        };
        run(vec![
            egui::Event::PointerMoved(at(0.25)),
            button(at(0.25), true),
        ]);
        run(vec![egui::Event::PointerMoved(at(0.75))]);
        run(vec![button(at(0.75), false)]);
        let send = texts
            .iter()
            .find(|(t, _)| t == "Send selection")
            .expect("the button is painted")
            .1
            .center();
        run(vec![egui::Event::PointerMoved(send), button(send, true)]);
        run(vec![button(send, false)]);
        match outcome {
            // About half the image: egui anchors the drag where it passed its threshold.
            Some(CropOutcome::Send(_, (w, h))) => {
                assert!((150..=250).contains(&w), "cropped width {w}");
                assert!((75..=125).contains(&h), "cropped height {h}");
            }
            Some(_) => panic!("the selection was not sent"),
            None => panic!("the dialog did not draw"),
        }
    }

    /// The crop dialog on an empty image reports a failure instead of uploading a texture.
    #[test]
    fn the_crop_dialog_refuses_an_empty_image() {
        let ctx = Context::default();
        let mut dialog = CropDialog::new(image::RgbaImage::new(0, 0));
        let mut hide = false;
        let mut outcome = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            outcome = Some(dialog.show(ui.ctx(), &mut hide));
        });
        out.textures_delta.clear();
        assert!(matches!(outcome, Some(CropOutcome::Failed(_))));
    }
}
