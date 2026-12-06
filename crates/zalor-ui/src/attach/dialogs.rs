//! The attachment dialogs: contact picker, bank accounts and the screenshot region selection.

use crate::i18n::{t, tf};
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, vec2};
use zalor_model::{BankCard, State, UserId};

use super::capture::{self, PixelRect};
use super::pick::MAX_PER_SEND;
use super::store::SavedAccount;
use crate::{modal, theme};

// ---- contact picker ---------------------------------------------------------------------------

/// "Share contact": pick up to [`MAX_PER_SEND`] friends; each becomes its own card (Zalo PC
/// `max_mem = 9`).
#[derive(Default)]
pub struct ContactPicker {
    query: String,
    selected: Vec<UserId>,
}

pub enum ContactOutcome {
    Open,
    Cancel,
    Send(Vec<UserId>),
}

impl ContactPicker {
    pub fn show(&mut self, ctx: &Context, state: &State) -> ContactOutcome {
        let me = state.account().map(|a| a.user_id.clone());
        let mut people: Vec<_> = state
            .profiles()
            .filter(|p| Some(&p.user_id) != me.as_ref() && !p.display_name.is_empty())
            .collect();
        people.sort_by_key(|p| p.display_name.to_lowercase());
        let (send, closed) = modal::show(
            ctx,
            "zalor-share-contact",
            t("attach.share_contact_title"),
            420.0,
            true,
            |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text(t("common.search_friends"))
                            .desired_width(380.0),
                    );
                });
                let q = self.query.to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for p in people
                            .iter()
                            .filter(|p| q.is_empty() || p.display_name.to_lowercase().contains(&q))
                        {
                            let mut on = self.selected.contains(&p.user_id);
                            let full = self.selected.len() >= MAX_PER_SEND && !on;
                            ui.horizontal(|ui| {
                                ui.add_space(16.0);
                                let r = ui.add_enabled(
                                    !full,
                                    egui::Checkbox::new(&mut on, &p.display_name),
                                );
                                if r.changed() {
                                    if on {
                                        self.selected.push(p.user_id.clone());
                                    } else {
                                        self.selected.retain(|u| u != &p.user_id);
                                    }
                                }
                            });
                        }
                        if people.is_empty() {
                            ui.label(t("attach.no_friends"));
                        }
                    });
                footer(ui, |ui| {
                    let label = tf("attach.send_n", &[("n", &self.selected.len().to_string())]);
                    ui.add_enabled(!self.selected.is_empty(), egui::Button::new(label))
                        .clicked()
                })
            },
        );
        if send {
            ContactOutcome::Send(std::mem::take(&mut self.selected))
        } else if closed {
            ContactOutcome::Cancel
        } else {
            ContactOutcome::Open
        }
    }
}

fn footer<T>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> T) -> T {
    ui.add_space(8.0);
    let out = ui
        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(16.0);
            body(ui)
        })
        .inner;
    ui.add_space(12.0);
    out
}

// ---- bank accounts ----------------------------------------------------------------------------

/// "Send bank account": saved accounts (local file) and a form to add one.
#[derive(Default)]
pub struct BankDialog {
    chosen: Option<usize>,
    form: SavedAccount,
    bank_query: String,
    error: Option<String>,
}

pub enum BankOutcome {
    Open,
    Cancel,
    Send(BankCard),
    Save(SavedAccount),
    Delete(usize),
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
        let ((), closed) = modal::show(
            ctx,
            "zalor-bank-card",
            t("attach.send_bank_title"),
            440.0,
            true,
            |ui| {
                let p = theme::palette(ui);
                ui.add_space(8.0);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        if saved.is_empty() {
                            ui.label(t("attach.no_accounts"));
                        }
                        for (i, a) in saved.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let text = format!(
                                    "{} · {} · {}",
                                    a.bank_name, a.account_number, a.holder
                                );
                                if ui.radio(self.chosen == Some(i), text).clicked() {
                                    self.chosen = Some(i);
                                }
                                if ui.small_button(t("common.delete")).clicked() {
                                    outcome = Some(BankOutcome::Delete(i));
                                    self.chosen = None;
                                }
                            });
                        }
                        ui.separator();
                        ui.label(egui::RichText::new(t("attach.add_account")).strong());
                        self.bank_picker(ui, state);
                        ui.horizontal(|ui| {
                            ui.label(t("attach.account_number"));
                            ui.text_edit_singleline(&mut self.form.account_number);
                        });
                        ui.horizontal(|ui| {
                            ui.label(t("attach.account_holder"));
                            if ui.text_edit_singleline(&mut self.form.holder).changed() {
                                // The official form upper-cases as you type.
                                self.form.holder = self.form.holder.to_uppercase();
                            }
                        });
                        if let Some(e) = &self.error {
                            ui.colored_label(p.error, e);
                        }
                        if ui.button(t("attach.save_account")).clicked() {
                            match check_account(&self.form) {
                                Ok(()) => {
                                    let mut a = std::mem::take(&mut self.form);
                                    let holder = a.holder.trim().to_owned();
                                    a.holder = holder;
                                    outcome = Some(BankOutcome::Save(a));
                                    self.error = None;
                                }
                                Err(e) => self.error = Some(e.into()),
                            }
                        }
                    });
                let send = footer(ui, |ui| {
                    ui.add_enabled(
                        self.chosen.is_some_and(|i| i < saved.len()),
                        egui::Button::new(t("common.send")),
                    )
                    .clicked()
                });
                if send && let Some(a) = self.chosen.and_then(|i| saved.get(i)) {
                    outcome = Some(BankOutcome::Send(a.card()));
                }
            },
        );
        match outcome {
            Some(o) => o,
            None if closed => BankOutcome::Cancel,
            None => BankOutcome::Open,
        }
    }

    fn bank_picker(&mut self, ui: &mut Ui, state: &State) {
        let banks = state.banks();
        if banks.is_empty() {
            ui.horizontal(|ui| {
                ui.label(t("attach.bank_bin"));
                ui.text_edit_singleline(&mut self.form.bin)
                    .on_hover_text(t("attach.bank_loading"));
            });
            ui.horizontal(|ui| {
                ui.label(t("attach.bank_name"));
                ui.text_edit_singleline(&mut self.form.bank_name);
            });
            return;
        }
        let current = if self.form.bank_name.is_empty() {
            t("attach.choose_bank").to_owned()
        } else {
            self.form.bank_name.clone()
        };
        egui::ComboBox::from_id_salt("zalor-bank-list")
            .selected_text(current)
            .width(300.0)
            .height(300.0)
            .show_ui(ui, |ui| {
                ui.text_edit_singleline(&mut self.bank_query);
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
                    if ui.selectable_label(self.form.bin == b.bin, label).clicked() {
                        self.form.bin.clone_from(&b.bin);
                        self.form.bank_name = if b.short_name.is_empty() {
                            b.name.clone()
                        } else {
                            b.short_name.clone()
                        };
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
}

pub enum CropOutcome {
    Open,
    Cancel,
    Retake,
    /// PNG bytes and their dimensions.
    Send(Vec<u8>, (u32, u32)),
    Failed(String),
}

/// Largest side of the preview texture (GPU limits; the crop uses the full image).
const PREVIEW_MAX: u32 = 4096;

impl CropDialog {
    pub fn new(image: image::RgbaImage) -> Self {
        Self {
            image,
            texture: None,
            drag: None,
        }
    }

    fn selection(&self) -> Option<PixelRect> {
        let (a, b) = self.drag?;
        capture::selection(a, b, self.image.dimensions())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one modal: preview, selection and buttons"
    )]
    pub fn show(&mut self, ctx: &Context, hide_window: &mut bool) -> CropOutcome {
        let screen = ctx.content_rect().size();
        let width = (screen.x * 0.9).clamp(320.0, 1600.0);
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
            return CropOutcome::Failed("the capture has no pixels".into());
        };
        let (w, h) = self.image.dimensions();
        let mut outcome = CropOutcome::Open;
        let ((), closed) = modal::show(
            ctx,
            "zalor-screenshot",
            t("composer.screenshot"),
            width,
            true,
            |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(t("attach.drag_region"));
                });
                // Pixel sizes are far below f32's exact-integer range.
                #[expect(clippy::cast_precision_loss)]
                let aspect = h as f32 / w.max(1) as f32;
                let max = vec2(width - 32.0, (screen.y * 0.7).max(200.0));
                let mut size = vec2(max.x, max.x * aspect);
                if size.y > max.y {
                    size = vec2(max.y / aspect.max(f32::EPSILON), max.y);
                }
                let (rect, response) = ui
                    .horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.allocate_exact_size(size, Sense::drag())
                    })
                    .inner;
                ui.painter().image(
                    texture_id,
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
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
                    self.drag = Some((frac(p), frac(p)));
                }
                if response.dragged()
                    && let (Some(p), Some((a, _))) = (response.interact_pointer_pos(), self.drag)
                {
                    self.drag = Some((a, frac(p)));
                }
                if let Some(sel) = self.drag.filter(|_| self.selection().is_some()) {
                    let at = |f: (f32, f32)| {
                        rect.min + Vec2::new(f.0 * rect.width(), f.1 * rect.height())
                    };
                    let r = Rect::from_two_pos(at(sel.0), at(sel.1)).intersect(rect);
                    let shade = Color32::from_black_alpha(120);
                    for part in [
                        Rect::from_min_max(rect.min, Pos2::new(rect.max.x, r.min.y)),
                        Rect::from_min_max(Pos2::new(rect.min.x, r.max.y), rect.max),
                        Rect::from_min_max(
                            Pos2::new(rect.min.x, r.min.y),
                            Pos2::new(r.min.x, r.max.y),
                        ),
                        Rect::from_min_max(
                            Pos2::new(r.max.x, r.min.y),
                            Pos2::new(rect.max.x, r.max.y),
                        ),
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
                footer(ui, |ui| {
                    let sel = self.selection();
                    if ui
                        .add_enabled(sel.is_some(), egui::Button::new(t("attach.send_selection")))
                        .clicked()
                    {
                        outcome = encode(&self.image, sel);
                    }
                    if ui.button(t("attach.send_whole")).clicked() {
                        outcome = encode(&self.image, None);
                    }
                    if ui.button(t("attach.retake")).clicked() {
                        outcome = CropOutcome::Retake;
                    }
                    ui.checkbox(hide_window, t("attach.hide_while_capturing"));
                });
            },
        );
        if closed && matches!(outcome, CropOutcome::Open) {
            CropOutcome::Cancel
        } else {
            outcome
        }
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
