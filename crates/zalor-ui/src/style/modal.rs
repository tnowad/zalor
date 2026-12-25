//! The shared modal frame: a centred card with an 8 px radius
//! and a soft shadow over a dark scrim, a 48 px header with the title and a close button. In a
//! window narrower than [`crate::layout::PHONE_DIALOG_BELOW`] it is a full-screen sheet.
//! Some modals (Settings) own their title and only borrow the close button, at the card's
//! top-right corner: see [`Header::Hidden`].

use crate::i18n::t;
use crate::tokens::{radius, size, space, text};
use egui::{Align2, Context, CornerRadius, Frame, Id, Margin, Sense, Ui, vec2};

use crate::{icons, input_mode, layout, theme};

/// What the top of a modal looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    /// A 48 px title bar with a divider under it.
    Bar,
    /// The title bar without the divider (the body starts with its own cover or band).
    BarPlain,
    /// No title bar: the body draws its own title; the × floats at the card's top-right.
    Hidden,
}

/// Shows a modal titled `title`, `width` points wide. `closable` adds the × button and lets
/// Escape and the scrim close it. Returns what `body` returned and whether the modal was closed
/// (the close button, Escape or a click on the scrim).
pub fn show<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    body: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    show_with(ctx, id, title, width, closable, Header::Bar, body)
}

/// [`show`] with a choice of [`Header`].
pub fn show_with<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    header_kind: Header,
    body: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    let body = |ui: &mut Ui, _: f32| body(ui);
    let none = None::<fn(&mut Ui)>;
    card(ctx, id, title, width, closable, header_kind, body, none)
}

/// The width of the tools' column in such a layout, of a body `width` wide.
pub fn side_column(width: f32) -> f32 {
    (width * 0.6).min(400.0)
}

/// Whether a body `width` wide with `room` to show is better laid out side by side.
pub fn is_low(room: f32, width: f32) -> bool {
    room < 320.0 && width >= 500.0
}

/// [`show`] with buttons that stay on screen: `footer` is under the scrolling body, not in it.
/// `body` is told the height it has before it would scroll, to size a picture by.
pub fn show_pinned<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    body: impl FnOnce(&mut Ui, f32) -> T,
    footer: impl FnOnce(&mut Ui),
) -> (T, bool) {
    card(
        ctx,
        id,
        title,
        width,
        closable,
        Header::Bar,
        body,
        Some(footer),
    )
}

/// [`show_pinned`] for a form: `body` and `footer` take turns with `state`, and what `footer`
/// returns comes back (usually what [`crate::components::dialog::Footer::show`] says).
#[expect(clippy::too_many_arguments, reason = "a modal's parts")]
pub fn show_form<S: ?Sized, T: Default>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    state: &mut S,
    body: impl FnOnce(&mut Ui, &mut S),
    footer: impl FnOnce(&mut Ui, &mut S) -> T,
) -> (T, bool) {
    let header = Header::Bar;
    show_form_with(ctx, id, title, width, closable, header, state, body, footer)
}

/// [`show_form`] with a choice of [`Header`].
#[expect(clippy::too_many_arguments, reason = "a modal's parts")]
pub fn show_form_with<S: ?Sized, T: Default>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    header: Header,
    state: &mut S,
    body: impl FnOnce(&mut Ui, &mut S),
    footer: impl FnOnce(&mut Ui, &mut S) -> T,
) -> (T, bool) {
    let state = std::cell::RefCell::new(state);
    let mut out = T::default();
    let ((), closed) = card(
        ctx,
        id,
        title,
        width,
        closable,
        header,
        |ui, _| body(ui, &mut state.borrow_mut()),
        Some(|ui: &mut Ui| out = footer(ui, &mut state.borrow_mut())),
    );
    (out, closed)
}

#[expect(clippy::too_many_arguments, reason = "the two entry points' parts")]
fn card<T>(
    ctx: &Context,
    id: &str,
    title: &str,
    width: f32,
    closable: bool,
    header_kind: Header,
    body: impl FnOnce(&mut Ui, f32) -> T,
    footer: Option<impl FnOnce(&mut Ui)>,
) -> (T, bool) {
    let style = ctx.style_of(ctx.theme());
    let p = theme::palette_in(ctx, style.visuals.dark_mode);
    let mut close_button = false;
    // Small windows: the card shrinks to the window and its body scrolls. Phones: it is the
    // window.
    let screen = ctx.content_rect();
    let sheet = layout::is_phone_dialog(screen.width());
    let mut frame = Frame::new().fill(p.surface).inner_margin(Margin::ZERO);
    if !sheet {
        frame = frame
            .corner_radius(CornerRadius::same(radius::CARD))
            .shadow(style.visuals.window_shadow);
    }
    let width = fit_width(width, screen.width());
    // With enlarged text a long title takes a second line rather than being cut.
    let close_room = if closable { 2.0 * CLOSE_INSET } else { 16.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        theme::semibold(text::TITLE),
        p.text,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width - 16.0 - close_room,
        max_rows: if theme::text_scale() > 1.3 { 3 } else { 1 },
        break_anywhere: false,
        overflow_character: Some('\u{2026}'),
    };
    let title_galley = ctx.fonts_mut(|f| f.layout_job(job));
    let header_height = if header_kind == Header::Hidden {
        0.0
    } else {
        HEADER.max((title_galley.size().y + 16.0).ceil())
    };
    let margin = if sheet { 0.0 } else { MARGIN };
    // A pinned footer's height is only known once drawn; until then, one button's.
    let footer_id = Id::unique((id, "footer-height"));
    let footer_height = if footer.is_some() {
        ctx.data(|d| d.get_temp::<f32>(footer_id))
            .unwrap_or_else(|| input_mode::target(ctx, size::BUTTON) + 2.0 * space::L)
    } else {
        0.0
    };
    let max_body = (screen.height() - 2.0 * margin - header_height - footer_height).max(120.0);
    note_drawn(ctx, Id::unique(id));
    note_opener(ctx, Id::unique(id));
    let response = egui::Modal::new(Id::unique(id))
        .backdrop_color(p.scrim)
        .frame(frame)
        .show(ctx, |ui| {
            name_dialog(ui, title);
            ui.set_width(width);
            // The area offers only what its last size was, so a tall body never got the room it
            // asked for and scrolled inside a short card. Say how much there is.
            ui.set_max_height(max_body + header_height + footer_height);
            if sheet {
                ui.set_min_height(screen.height());
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().min;
            if header_kind != Header::Hidden {
                let size = vec2(width, header_height);
                let (header, _) = ui.allocate_exact_size(size, Sense::hover());
                let galley = title_galley;
                let at = header.left_center() + vec2(16.0, -galley.size().y / 2.0);
                ui.painter().galley(at, galley, p.text);
                if closable {
                    close_button = close(ui, header.right_center() - vec2(CLOSE_INSET, 0.0));
                }
                if header_kind == Header::Bar {
                    ui.painter()
                        .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));
                }
            }
            ui.spacing_mut().item_spacing.y = space::S;
            let scrolled = egui::ScrollArea::vertical()
                .id_salt((id, "body"))
                .max_height(max_body)
                .auto_shrink([false, true])
                .show(ui, |ui| body(ui, max_body));
            crate::components::scroll::finger_scroll(ui, &scrolled);
            let result = scrolled.inner;
            if let Some(footer) = footer {
                let top = ui.cursor().min.y;
                ui.add_space(space::L);
                footer(ui);
                ui.add_space(space::L);
                let height = ui.cursor().min.y - top;
                if (height - footer_height).abs() > 0.5 {
                    ui.ctx().data_mut(|d| d.insert_temp(footer_id, height));
                    ui.ctx().request_repaint();
                }
            }
            if header_kind == Header::Hidden && closable {
                // Drawn after the body so it is on top of whatever the body put there.
                close_button = close(ui, top + vec2(width - CLOSE_INSET, CLOSE_INSET));
            }
            result
        });
    // Under a viewer Escape is the viewer's: asking the dialog would take the key from it.
    let under = crate::front::viewer_over(ctx, response.response.layer_id);
    let closed = close_button || (closable && !under && response.should_close());
    (response.inner, closed)
}

/// Tells a screen reader that this is a dialog, what it is called and that what is behind it
/// is out of reach.
pub(crate) fn name_dialog(ui: &Ui, title: &str) {
    let mut frame = Some(ui.stack());
    let mut dialog = ui.scope_id();
    while let Some(at) = frame {
        if at.kind() == Some(egui::UiKind::Modal) {
            dialog = at.scope_id;
        }
        frame = at.parent.as_ref();
    }
    ui.ctx().accesskit_node_builder(dialog, |node| {
        node.set_role(egui::accesskit::Role::Dialog);
        node.set_label(title);
        node.set_modal();
    });
}

/// The modals drawn in the latest pass.
#[derive(Clone, Default)]
struct Drawn {
    pass: u64,
    ids: Vec<Id>,
}

fn drawn_id() -> Id {
    Id::unique("zalor-modals-drawn")
}

fn note_drawn(ctx: &Context, id: Id) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let drawn = d.get_temp_mut_or_default::<Drawn>(drawn_id());
        if drawn.pass != pass {
            drawn.pass = pass;
            drawn.ids.clear();
        }
        if !drawn.ids.contains(&id) {
            drawn.ids.push(id);
        }
    });
}

/// The modals on screen: those of this pass, or between passes of the last one. egui only
/// tells the topmost.
pub(crate) fn drawn(ctx: &Context) -> Vec<Id> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<Drawn>(drawn_id()))
        .filter(|drawn| drawn.pass + 1 >= pass)
        .map(|drawn| drawn.ids)
        .unwrap_or_default()
}

/// An open modal and what had the keyboard focus when it opened.
#[derive(Clone)]
struct Opened {
    modal: Id,
    focus: Option<Id>,
    pass: u64,
}

fn opened_id(ctx: &Context) -> Id {
    Id::unique(("zalor-modals-opened", ctx.viewport_id()))
}

fn note_opener(ctx: &Context, modal: Id) {
    let pass = ctx.cumulative_pass_nr();
    let focus = ctx.memory(egui::Memory::focused);
    let key = opened_id(ctx);
    ctx.data_mut(|d| {
        let open = d.get_temp_mut_or_default::<Vec<Opened>>(key);
        match open.iter_mut().find(|o| o.modal == modal) {
            Some(o) => o.pass = pass,
            None => open.push(Opened { modal, focus, pass }),
        }
    });
}

/// Call at the end of each pass: a modal that was not drawn in it has closed, and the focus
/// goes back to what had it before the modal opened.
pub fn restore_focus(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    let key = opened_id(ctx);
    let closed = ctx.data_mut(|d| {
        let open = d.get_temp_mut_or_default::<Vec<Opened>>(key);
        // The one opened first of those that closed: under it lies where the user was.
        let closed = open.iter().find(|o| o.pass != pass).and_then(|o| o.focus);
        open.retain(|o| o.pass == pass);
        closed
    });
    if let Some(focus) = closed {
        ctx.data_mut(|d| d.insert_temp(given_back_id(), pass));
        ctx.memory_mut(|m| m.request_focus(focus));
        ctx.request_repaint();
    }
}

fn given_back_id() -> Id {
    Id::unique("zalor-modals-focus-given-back")
}

/// Whether [`restore_focus`] gave the focus back in this pass: the dialog it came from is
/// still noted as on top, though it is gone.
pub(crate) fn gave_focus_back(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(given_back_id())) == Some(ctx.cumulative_pass_nr())
}

/// Distance of the × button's centre from the card's top and right edges.
const CLOSE_INSET: f32 = 24.0;

/// The × button, centred on `centre`: a 32 px target (44 in touch mode) with a thin 18 px cross.
/// Returns whether it was clicked.
fn close(ui: &mut Ui, centre: egui::Pos2) -> bool {
    let p = theme::palette(ui);
    let side = input_mode::target(ui.ctx(), 32.0);
    let rect = egui::Rect::from_center_size(centre, vec2(side, side));
    let response = ui
        .interact(rect, ui.scope_id().with("modal-close"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("common.close"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("common.close")));
    if response.hovered() {
        ui.painter().rect_filled(rect, radius::CONTROL, p.row_hover);
    }
    crate::components::focus_ring(ui, &response, rect, 6.0, p.primary);
    ui.painter().text(
        centre,
        Align2::CENTER_CENTER,
        icons::X,
        egui::FontId::proportional(size::ICON),
        p.text,
    );
    response.clicked()
}

/// Space kept between a modal and the window's edges.
const MARGIN: f32 = 12.0;
const HEADER: f32 = 48.0;

/// The width of a modal that wants `width` in a window `screen` wide.
pub fn fit_width(width: f32, screen: f32) -> f32 {
    if layout::is_phone_dialog(screen) {
        screen
    } else {
        width.min(screen - 2.0 * MARGIN)
    }
}

/// `ui.set_max_width` for a modal body: never wider than the room there is, so a fixed text
/// column does not run off a narrow sheet.
pub fn max_width(ui: &mut Ui, width: f32) {
    ui.set_max_width(width.min(ui.available_width()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::float_cmp, reason = "exact constants and clamped values")]
    fn modals_fit_small_windows() {
        assert_eq!(fit_width(400.0, 1280.0), 400.0);
        assert_eq!(fit_width(720.0, 640.0), 640.0 - 2.0 * MARGIN);
        // Sheets: the whole window, whatever the card wanted.
        assert_eq!(fit_width(720.0, 480.0), 480.0);
        assert_eq!(fit_width(400.0, 599.0), 599.0);
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn focus_returns_to_the_opener_when_a_modal_closes() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut text = String::new();
        let mut inside = String::new();
        let opener = std::cell::Cell::new(None);
        let mut frame = |open: bool| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let response = ui.text_edit_singleline(&mut text);
                if opener.get().is_none() {
                    response.request_focus();
                }
                opener.set(Some(response.id));
                if open {
                    show(ui.ctx(), "t", "Title", 300.0, true, |ui| {
                        ui.text_edit_singleline(&mut inside).request_focus();
                    });
                }
                restore_focus(ui.ctx());
            })
            .textures_delta
            .clear();
        };
        frame(false);
        frame(true);
        frame(true);
        assert_ne!(ctx.memory(egui::Memory::focused), opener.get());
        frame(false);
        frame(false);
        assert_eq!(ctx.memory(egui::Memory::focused), opener.get());
    }
}
