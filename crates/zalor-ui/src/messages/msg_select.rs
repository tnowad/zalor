//! Selecting and copying message text: drag / double-click / triple-click selection inside one
//! bubble, Ctrl+C, the right-click link and selection items, and the multi-message selection mode
//! (the official client's "Select message": a check on every row and an action bar with
//! "Copy text", Delete and Cancel; Shift-click selects a range).
//!
//! The log paints its text itself (galleys), so the browser's native selection of the official
//! client has no equivalent here: the selection is kept in the egui context's temp data.
//!
//! With a finger a drag scrolls the log, so dragging selects only in the bubble the message
//! menu's "Select text" opened ([`text_mode`]), which a bar with Copy and Done ends.

use crate::platform::outward::{Dragged, TextAction, pulled};
use crate::tokens::{radius, text};
use std::ops::Range;
use std::sync::Arc;

use egui::epaint::text::cursor::CCursor;
use egui::{Context, Galley, Id, Pos2, Rect, Response, Sense, Stroke, Ui, vec2};
use std::path::PathBuf;
use zalor_model::recall::{MAX_PER_DELETE, MAX_PER_RECALL, MAX_SELECTED};
use zalor_model::{ConvId, Message, State};

use crate::components::button::Button;
use crate::i18n::{t, tf};
use crate::tokens::space;
use crate::{icons, theme, time_fmt};

/// The selection inside one text body.
#[derive(Clone, Default)]
struct Sel {
    uid: u64,
    anchor: usize,
    cursor: usize,
    /// The selected characters, kept for Ctrl+C and the context menu.
    text: String,
    /// Where `text` starts in the message's text, in UTF-16 units.
    start: u32,
}

zalo_redact::redacted_debug!(struct Sel { uid, anchor, cursor, start });

/// What a right-click on a bubble found under the pointer, for its menu.
#[derive(Clone, Debug, Default)]
pub(crate) struct MenuCtx {
    uid: u64,
    pub link: Option<String>,
    pub selected: Option<String>,
    /// Where `selected` starts, in UTF-16 units.
    pub selected_at: u32,
}

/// Multi-message selection state.
#[derive(Clone, Debug, Default)]
pub(crate) struct Multi {
    conv: String,
    /// Row ids, in the order they were picked.
    pub selected: Vec<u64>,
    last: Option<u64>,
    /// A row clicked this frame (uid, shift held), applied by the log, which knows the row order.
    click: Option<(u64, bool)>,
    /// A line shown in the bar for a moment (a limit was hit), with the time it was set.
    notice: Option<(String, f64)>,
}

/// What a button of the selection bar asks for; the log turns it into a [`crate::LogAction`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BarAction {
    Forward(Vec<u64>),
    Recall(Vec<u64>),
    Delete(Vec<u64>),
}

/// The selection bar's width when the log has room for it: its buttons on one line.
const BAR_WIDTH: f32 = 600.0;

/// Seconds a bar notice stays.
const NOTICE_SECS: f64 = 3.0;

fn sel_id() -> Id {
    Id::NULL.with("zalor-text-selection")
}
fn menu_id() -> Id {
    Id::NULL.with("zalor-text-menu")
}
fn multi_id() -> Id {
    Id::NULL.with("zalor-multi-select")
}

/// Whether the pointer in use is a finger. The one place the message list decides: it reads a
/// gesture in progress, so it does not wait for the lift as [`crate::input_mode::mode`] does.
pub(crate) fn touch_input(ctx: &Context) -> bool {
    crate::input_mode::touching(ctx)
}

// ---- touch text selection ------------------------------------------------------------------

fn text_mode_id() -> Id {
    Id::NULL.with("zalor-text-mode")
}

/// The conversation and row id of the message "Select text" is on.
pub(crate) fn text_mode(ctx: &Context) -> Option<(String, u64)> {
    ctx.data(|d| d.get_temp::<(String, u64)>(text_mode_id()))
}

pub(crate) fn begin_text(ctx: &Context, conv: &str, uid: u64) {
    ctx.data_mut(|d| {
        d.remove::<Sel>(sel_id());
        d.insert_temp(text_mode_id(), (conv.to_owned(), uid));
    });
}

pub(crate) fn end_text(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove::<Sel>(sel_id());
        d.remove::<(String, u64)>(text_mode_id());
    });
}

/// The bar at the top of the log while "Select text" is on, plus Esc. The mode ends when its
/// message is deleted or recalled.
pub(crate) fn text_bar(ctx: &Context, state: &State, messages: &[&Message], area: Rect) {
    let Some((conv, uid)) = text_mode(ctx) else {
        return;
    };
    let gone = !messages
        .iter()
        .any(|m| m.uid == uid && m.body.text().is_some());
    if gone || ctx.input(crate::app::plain_escape) {
        end_text(ctx);
        return;
    }
    let blocked = state.sharing_blocked(&ConvId::new(&conv));
    let selected = ctx
        .data(|d| d.get_temp::<Sel>(sel_id()))
        .map(|s| s.text)
        .filter(|s| !s.is_empty() && !blocked);
    egui::Area::new(text_mode_id().with("bar"))
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(Pos2::new(area.center().x, area.min.y + 8.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(t("msg.select_text"));
                    if let Some(text) = &selected {
                        outward_buttons(ui, text);
                    }
                    let copy =
                        Button::secondary(t("msg.select_text_copy")).enabled(selected.is_some());
                    if ui.add(copy).clicked()
                        && let Some(text) = selected
                    {
                        ui.ctx().copy_text(text);
                        end_text(ui.ctx());
                    }
                    if ui
                        .add(Button::secondary(t("msg.select_text_done")))
                        .clicked()
                    {
                        end_text(ui.ctx());
                    }
                });
            });
        });
}

/// Android's Translate and Define on the selection, and a handle that drags it to another app.
fn outward_buttons(ui: &mut Ui, text: &str) {
    let Some(platform) = crate::platform::get() else {
        return;
    };
    let id = egui::Id::unique("zalor-text-actions");
    // Asked once per selection mode: the answer crosses into Java.
    let actions = ui.data(|d| d.get_temp::<Vec<TextAction>>(id));
    let actions = actions.unwrap_or_else(|| {
        let actions = platform.text_actions();
        ui.data_mut(|d| d.insert_temp(id, actions.clone()));
        actions
    });
    for action in actions {
        let label = match action {
            TextAction::Translate => t("msg.system_translate"),
            TextAction::Define => t("msg.system_define"),
        };
        if ui.add(Button::secondary(label)).clicked() {
            platform.text_action(action, text);
        }
    }
    if platform.drags_out() {
        let handle = ui.add(Button::secondary(t("msg.drag_out")));
        if pulled(ui, handle.rect) {
            platform.drag_out(Dragged::Text(text.to_owned()));
        }
    }
}

/// The source text of the characters of `galley` between `a` and `b` (either order): an emoji
/// comes back as its code points and an emoticon as its spelling (`:)`), not as the marker and
/// the fallback emoji it was laid out with ([`crate::emoji_art::decode`]).
fn slice(galley: &Galley, a: usize, b: usize) -> String {
    crate::emoji_art::source_slice(&galley.job.text, a.min(b), a.max(b))
}

/// The word around character `at` of `text`: a run of alphanumerics, or of the same kind of
/// other character.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return 0..0;
    }
    let at = at.min(chars.len() - 1);
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let k = kind(chars[at]);
    let mut lo = at;
    while lo > 0 && kind(chars[lo - 1]) == k {
        lo -= 1;
    }
    let mut hi = at + 1;
    while hi < chars.len() && kind(chars[hi]) == k {
        hi += 1;
    }
    lo..hi
}

fn paint_selection(ui: &Ui, galley: &Galley, pos: Pos2, ends: (usize, usize)) {
    let (lo, hi) = (ends.0.min(ends.1), ends.0.max(ends.1));
    if lo == hi {
        return;
    }
    let color = ui.visuals().selection.bg_fill;
    let mut start = 0;
    for row in &galley.rows {
        let len = row.row.char_count_excluding_newline().0;
        let (s, e) = (lo.max(start), hi.min(start + len));
        if s < e {
            let r0 = galley.pos_from_cursor(CCursor::new(s));
            let r1 = galley.pos_from_cursor(CCursor::new(e));
            let rect = Rect::from_min_max(
                Pos2::new(r0.min.x, r0.min.y),
                Pos2::new(r1.min.x.max(r0.min.x + 1.0), r0.max.y),
            )
            .translate(pos.to_vec2());
            ui.painter().rect_filled(rect, radius::HAIR, color);
        }
        start += len + usize::from(row.ends_with_newline);
    }
}

/// Selection, hover cursor and right-click bookkeeping for the text `galley` drawn at `pos` in the
/// bubble whose interaction is `response` (`Sense::click_and_drag`). Call it before the galley is
/// painted so the highlight sits behind the text. `links` are the body's character ranges.
pub(crate) fn text_gestures(
    ui: &Ui,
    uid: u64,
    galley: &Arc<Galley>,
    pos: Pos2,
    response: &Response,
    links: &[(Range<usize>, String)],
) {
    let ctx = ui.ctx();
    if multi_active(ctx) {
        return;
    }
    let area = Rect::from_min_size(pos, galley.size()).expand(3.0);
    let index_at = |p: Pos2| {
        galley
            .cursor_from_pos((p - pos).max(vec2(0.0, 0.0)))
            .index
            .0
    };
    let mut sel: Option<Sel> = ctx.data(|d| d.get_temp(sel_id()));
    let origin = response.interact_pointer_pos();
    if response.hovered() && response.hover_pos().is_some_and(|p| area.contains(p)) {
        ctx.set_cursor_icon(egui::CursorIcon::Text);
    }
    let fresh = |anchor: usize, cursor: usize| Sel {
        uid,
        anchor,
        cursor,
        text: String::new(),
        start: 0,
    };
    // A finger selects by dragging only where "Select text" is on.
    let drag_selects = !touch_input(ctx) || text_mode(ctx).is_some_and(|(_, m)| m == uid);
    if drag_selects
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(o) = origin.filter(|o| area.contains(*o))
    {
        let i = index_at(o);
        sel = Some(fresh(i, i));
    } else if response.dragged_by(egui::PointerButton::Primary)
        && let Some(s) = sel.as_mut().filter(|s| s.uid == uid)
        && let Some(p) = ui.input(|i| i.pointer.latest_pos())
    {
        s.cursor = index_at(p);
    } else if response.triple_clicked() && origin.is_some_and(|o| area.contains(o)) {
        sel = Some(fresh(0, galley.job.text.chars().count()));
    } else if response.double_clicked()
        && let Some(o) = origin.filter(|o| area.contains(*o))
    {
        let w = word_at(&galley.job.text, index_at(o));
        sel = Some(fresh(w.start, w.end));
    }
    if let Some(s) = sel.as_mut().filter(|s| s.uid == uid) {
        s.text = slice(galley, s.anchor, s.cursor);
        let before = slice(galley, 0, s.anchor.min(s.cursor));
        s.start = u32::try_from(before.encode_utf16().count()).unwrap_or(u32::MAX);
        paint_selection(ui, galley, pos, (s.anchor, s.cursor));
    }
    if response.secondary_clicked() {
        let link = origin
            .filter(|o| area.contains(*o))
            .map(index_at)
            .and_then(|i| links.iter().find(|(r, _)| r.contains(&i)))
            .map(|(_, url)| url.clone());
        let picked = sel.as_ref().filter(|s| s.uid == uid && !s.text.is_empty());
        let selected = picked.map(|s| s.text.clone());
        let selected_at = picked.map_or(0, |s| s.start);
        ctx.data_mut(|d| {
            d.insert_temp(
                menu_id(),
                MenuCtx {
                    uid,
                    link,
                    selected,
                    selected_at,
                },
            )
        });
    }
    ctx.data_mut(|d| {
        if let Some(s) = sel {
            d.insert_temp(sel_id(), s);
        } else {
            d.remove::<Sel>(sel_id());
        }
    });
}

/// What the last right-click on message `uid` found.
pub(crate) fn menu_ctx(ctx: &Context, uid: u64) -> MenuCtx {
    ctx.data(|d| d.get_temp::<MenuCtx>(menu_id()))
        .filter(|m| m.uid == uid)
        .unwrap_or_default()
}

/// A press anywhere clears the text selection (a new one starts on the drag). "Select text"
/// keeps it, for the bar's Copy.
pub(crate) fn clear_on_press(ctx: &Context) {
    if text_mode(ctx).is_none()
        && ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
    {
        ctx.data_mut(|d| d.remove::<Sel>(sel_id()));
    }
}

// ---- multi-message selection ---------------------------------------------------------------

/// Whether the selection mode is on in `conv`.
pub(crate) fn multi_in(ctx: &Context, conv: &str) -> bool {
    multi_get(ctx).is_some_and(|m| m.conv == conv)
}

/// Ends the selection: its messages are of the account that is leaving.
pub(crate) fn forget(ctx: &Context) {
    multi_set(ctx, None);
}

pub(crate) fn multi_active(ctx: &Context) -> bool {
    multi_get(ctx).is_some()
}

fn multi_get(ctx: &Context) -> Option<Multi> {
    ctx.data(|d| d.get_temp::<Option<Multi>>(multi_id()))
        .flatten()
}

fn multi_set(ctx: &Context, m: Option<Multi>) {
    ctx.data_mut(|d| d.insert_temp(multi_id(), m));
}

/// Enters selection mode with `uid` ticked.
pub(crate) fn begin(ctx: &Context, conv: &str, uid: u64) {
    end_text(ctx);
    multi_set(
        ctx,
        Some(Multi {
            conv: conv.to_owned(),
            selected: vec![uid],
            last: Some(uid),
            click: None,
            notice: None,
        }),
    );
}

pub(crate) fn cancel(ctx: &Context) {
    multi_set(ctx, None);
}

/// Leaves the modes when the log shows another conversation. "Select text" also ends when the
/// log was not shown for a pass: the conversation was closed and opened again.
pub(crate) fn sync_conv(ctx: &Context, conv: &str) {
    let pass = ctx.cumulative_pass_nr();
    let last = Id::NULL.with("zalor-log-shown-pass");
    let before = ctx.data_mut(|d| {
        let before = d.get_temp::<u64>(last);
        d.insert_temp(last, pass);
        before
    });
    let away = before.is_some_and(|b| b + 1 < pass);
    if text_mode(ctx).is_some_and(|(c, _)| away || c != conv) {
        end_text(ctx);
    }
    if multi_get(ctx).is_some_and(|m| m.conv != conv) {
        cancel(ctx);
    }
}

/// Draws row `rect`'s check and takes its clicks while the mode is on.
pub(crate) fn row_overlay(ui: &Ui, uid: u64, rect: Rect, bubble: Rect) {
    let Some(multi) = multi_get(ui.ctx()) else {
        return;
    };
    let on = multi.selected.contains(&uid);
    let p = theme::palette(ui);
    if on {
        ui.painter()
            .rect_filled(rect, 0.0, p.primary.gamma_multiply(0.10));
    }
    let centre = Pos2::new(rect.min.x + 14.0, bubble.min.y + 14.0);
    if on {
        ui.painter().circle_filled(centre, 8.0, p.primary_fill);
        ui.painter().text(
            centre,
            egui::Align2::CENTER_CENTER,
            icons::CHECK,
            crate::theme::regular(text::BADGE),
            crate::tokens::overlay::FG,
        );
    } else {
        ui.painter()
            .circle_stroke(centre, 8.0, Stroke::new(1.5, p.text_secondary));
    }
    let r = ui
        .interact(rect, ui.scope_id().with(("multi-row", uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| {
        let label = crate::i18n::t("msg.select");
        egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label)
    });
    if r.clicked() {
        let shift = ui.input(|i| i.modifiers.shift);
        if let Some(mut m) = multi_get(ui.ctx()) {
            m.click = Some((uid, shift));
            multi_set(ui.ctx(), Some(m));
        }
    }
}

/// Applies the row clicked last frame; `order` is the rows' ids, top to bottom.
pub(crate) fn apply_click(ctx: &Context, order: &[u64]) {
    let Some(mut m) = multi_get(ctx) else { return };
    let Some((uid, shift)) = m.click.take() else {
        return;
    };
    if !toggle(&mut m, order, uid, shift) {
        // `STR_SELECT_LIMIT_MSG_ERR`
        m.notice = Some((t("recall.select_limit").to_owned(), ctx.input(|i| i.time)));
    }
    multi_set(ctx, Some(m));
    ctx.request_repaint();
}

/// Ticks or unticks; false when the selection hit [`MAX_SELECTED`] (the original's
/// `limitSelectedItem`: the pick that would go over is refused, a range stops at the limit).
fn toggle(m: &mut Multi, order: &[u64], uid: u64, shift: bool) -> bool {
    let pos = |u: u64| order.iter().position(|o| *o == u);
    let mut within = true;
    if let (true, Some(last), Some(to)) = (shift, m.last.and_then(pos), pos(uid)) {
        for u in &order[last.min(to)..=last.max(to)] {
            if m.selected.contains(u) {
                continue;
            }
            if m.selected.len() >= MAX_SELECTED {
                within = false;
                break;
            }
            m.selected.push(*u);
        }
    } else if let Some(i) = m.selected.iter().position(|u| *u == uid) {
        m.selected.remove(i);
    } else if m.selected.len() >= MAX_SELECTED {
        return false;
    } else {
        m.selected.push(uid);
    }
    m.last = Some(uid);
    within
}

/// The line `[14:05 17/12/2026] Name: text` of the official client's "copy text" of several
/// messages (`_getTextCopyMultiMsg`), or `None` for a message without text.
fn line(state: &State, m: &Message) -> Option<String> {
    let text = match m.body.text() {
        Some(t) => t.to_owned(),
        None => match &m.body {
            zalor_model::MessageBody::Attachment(a) => {
                let c = a.caption().unwrap_or_default();
                if c.is_empty() {
                    a.name.clone()
                } else {
                    c.to_owned()
                }
            }
            _ => String::new(),
        },
    };
    if text.is_empty() {
        return None;
    }
    let when = time_fmt::local_naive(m.ts)
        .map(|t| crate::locale_fmt::clock_date(&t))
        .unwrap_or_default();
    Some(format!(
        "[{when}] {}: {text}",
        state.display_name(&m.sender)
    ))
}

/// The selected messages as text, oldest first.
pub(crate) fn multi_text(state: &State, messages: &[&Message], selected: &[u64]) -> String {
    let lines: Vec<String> = messages
        .iter()
        .filter(|m| selected.contains(&m.uid))
        .filter_map(|m| line(state, m))
        .collect();
    lines.join("\n")
}

/// The bar at the bottom of the log while the mode is on, plus Esc and Ctrl+C. `messages` are the
/// window's rows in order. Buttons as in the official bar (`div_SelectedMsg_*`, 656300): Share
/// (only when every selected message can be forwarded), Copy text, Recall (only when every
/// one can be recalled, at most 50), Delete, Cancel. Returns what a button asked for.
#[expect(
    clippy::too_many_lines,
    reason = "one bar: its buttons and their rules"
)]
pub(crate) fn action_bar(
    ctx: &Context,
    state: &State,
    messages: &[&Message],
    area: Rect,
) -> Option<BarAction> {
    let mut m = multi_get(ctx)?;
    let mut out = None;
    if ctx.input(crate::app::plain_escape) {
        cancel(ctx);
        return None;
    }
    let conv = ConvId::new(&m.conv);
    let blocked = state.sharing_blocked(&conv);
    if !blocked
        && !ctx.egui_wants_keyboard_input()
        && ctx.input(|i| i.events.contains(&egui::Event::Copy))
    {
        ctx.copy_text(multi_text(state, messages, &m.selected));
    }
    let now = time_fmt::now().millis();
    let any = !m.selected.is_empty();
    let can_share = state.can_forward_all(&conv, &m.selected);
    let can_recall =
        state.can_recall_all(&conv, &m.selected, now) && m.selected.len() <= MAX_PER_RECALL;
    let time = ctx.input(|i| i.time);
    let notice = m
        .notice
        .clone()
        .filter(|(_, at)| time - at < NOTICE_SECS)
        .map(|(text, _)| text);
    if notice.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    let width = BAR_WIDTH.min(area.width() - 2.0 * space::M);
    // Narrower than its one line: the count on its own line and the buttons wrapped under it.
    let narrow = width < BAR_WIDTH;
    egui::Area::new(multi_id().with("bar"))
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(Pos2::new(area.center().x, area.max.y - space::L))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width - 2.0 * space::M - 4.0);
                let count = tf("msg.selected_n", &[("n", &m.selected.len().to_string())]);
                let mut buttons = |ui: &mut Ui, order: [usize; 5]| {
                    for button in order {
                        match button {
                            0 => {
                                if ui.add(Button::secondary(t("common.cancel"))).clicked() {
                                    cancel(ui.ctx());
                                }
                            }
                            1 => {
                                let delete = Button::secondary(t("common.delete")).enabled(any);
                                if ui.add(delete).clicked() {
                                    if m.selected.len() > MAX_PER_DELETE {
                                        // `STR_NOT_DEL_MULTIPLE_MSG`
                                        m.notice = Some((
                                            tf(
                                                "recall.delete_too_many",
                                                &[("n", &MAX_PER_DELETE.to_string())],
                                            ),
                                            time,
                                        ));
                                        multi_set(ui.ctx(), Some(m.clone()));
                                    } else {
                                        out = Some(BarAction::Delete(m.selected.clone()));
                                    }
                                }
                            }
                            2 => {
                                let recall =
                                    Button::secondary(t("recall.menu")).enabled(can_recall);
                                if ui.add(recall).clicked() {
                                    out = Some(BarAction::Recall(m.selected.clone()));
                                }
                            }
                            3 => {
                                let copy =
                                    Button::secondary(t("msg.copy_multi")).enabled(any && !blocked);
                                if ui
                                    .add(copy)
                                    .on_disabled_hover_text(if blocked {
                                        t("sharing.on")
                                    } else {
                                        ""
                                    })
                                    .clicked()
                                {
                                    ui.ctx().copy_text(multi_text(state, messages, &m.selected));
                                    cancel(ui.ctx());
                                }
                            }
                            _ => {
                                let share = Button::secondary(t("recall.share")).enabled(can_share);
                                if ui.add(share).clicked() {
                                    out = Some(BarAction::Forward(m.selected.clone()));
                                }
                            }
                        }
                    }
                };
                if narrow {
                    ui.label(count);
                    ui.horizontal_wrapped(|ui| buttons(ui, [4, 3, 2, 1, 0]));
                } else {
                    ui.horizontal(|ui| {
                        ui.label(count);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            buttons(ui, [0, 1, 2, 3, 4]);
                        });
                    });
                }
                if let Some(platform) = crate::platform::get().filter(|_| !blocked && any) {
                    system_buttons(ui, platform.as_ref(), state, messages, &m.selected);
                }
                if let Some(text) = &notice {
                    crate::components::note::error(ui, text);
                }
            });
        });
    out
}

/// What of the selected messages can leave for another app: their words, and the files of
/// their attachments that are on this phone. Also says how many attachments are not.
fn outward(
    state: &State,
    messages: &[&Message],
    selected: &[u64],
) -> (String, Vec<PathBuf>, usize) {
    let chosen: Vec<&Message> = messages
        .iter()
        .copied()
        .filter(|m| selected.contains(&m.uid))
        .collect();
    let words: Vec<String> = match chosen.as_slice() {
        [one] => one.body.text().map(str::to_owned).into_iter().collect(),
        many => many
            .iter()
            .filter(|m| m.body.text().is_some())
            .filter_map(|m| line(state, m))
            .collect(),
    };
    let mut files = Vec::new();
    let mut missing = 0;
    for m in chosen {
        let zalor_model::MessageBody::Attachment(a) = &m.body else {
            continue;
        };
        let Some(url) = a.viewer_url() else { continue };
        match state.downloaded_path(url) {
            Some(path) => files.push(PathBuf::from(path)),
            None => missing += 1,
        }
    }
    (words.join("\n"), files, missing)
}

/// The bar's "Share" to another app and the handle that drags there. Only where sharing is not
/// blocked; the caller says so.
fn system_buttons(
    ui: &mut Ui,
    platform: &dyn crate::platform::Platform,
    state: &State,
    messages: &[&Message],
    selected: &[u64],
) {
    let (text, files, missing) = outward(state, messages, selected);
    if text.is_empty() && files.is_empty() && missing == 0 {
        return;
    }
    let any = !text.is_empty() || !files.is_empty();
    ui.horizontal_wrapped(|ui| {
        let share = Button::secondary(t("platform.share")).enabled(any);
        if ui.add(share).clicked() {
            platform.share((!text.is_empty()).then_some(text.as_str()), &files);
        }
        if platform.drags_out() {
            let handle = ui.add(Button::secondary(t("msg.drag_out")).enabled(any));
            if any && pulled(ui, handle.rect) {
                platform.drag_out(if files.is_empty() {
                    Dragged::Text(text.clone())
                } else {
                    Dragged::Files(files.clone())
                });
            }
        }
        if missing > 0 {
            let n = missing.to_string();
            crate::components::note::muted(ui, tf("msg.share_missing", &[("n", &n)]));
        }
    });
}

/// Ctrl+C on a text selection when no text field has the keyboard.
pub(crate) fn copy_shortcut(ctx: &Context) {
    if multi_active(ctx) || ctx.egui_wants_keyboard_input() {
        return;
    }
    if ctx.input(|i| i.events.contains(&egui::Event::Copy))
        && let Some(s) = ctx.data(|d| d.get_temp::<Sel>(sel_id()))
        && !s.text.is_empty()
    {
        ctx.copy_text(s.text);
    }
}

/// The text selected right now (tests).
#[cfg(test)]
pub(crate) fn selected_text(ctx: &Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<Sel>(sel_id()))
        .map(|s| s.text)
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_a_selection_gives_the_source_text_of_emoji_and_emoticons() {
        use zalor_model::MessageBody;
        let text = "hi :) /-heart 👨\u{200d}👩\u{200d}👧 ok";
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut copied = (String::new(), String::new(), 0);
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let (job, _) = crate::composer::styled::message_job(
                &MessageBody::Text(text.to_owned()),
                &theme::LIGHT,
                400.0,
            )
            .unwrap();
            let galley = ui.painter().layout_job(job);
            let n = galley.job.text.chars().count();
            copied.0 = slice(&galley, 0, n);
            // Either order, and the selection of the whole second half.
            copied.1 = slice(&galley, n, 3);
            copied.2 = n;
        });
        frame.textures_delta.clear();
        assert_eq!(copied.0, text);
        assert!(
            copied.1.ends_with("ok") && copied.1.contains("/-heart"),
            "{:?}",
            copied.1
        );
        assert_ne!(copied.2, text.chars().count());
    }

    #[test]
    fn what_leaves_is_the_words_and_the_files_at_hand() {
        let (state, conv, uid) =
            crate::msg_menu::tests::state_with(zalor_model::MessageBody::Text("see you".into()));
        let messages: Vec<&Message> = state.messages(&conv).unwrap().iter().collect();
        let (text, files, missing) = outward(&state, &messages, &[uid]);
        assert_eq!((text.as_str(), files.len(), missing), ("see you", 0, 0));
        assert_eq!(outward(&state, &messages, &[]).0, "");
    }

    #[test]
    fn words_are_runs_of_the_same_kind() {
        assert_eq!(word_at("xin chào bạn", 5), 4..8);
        assert_eq!(word_at("a, b", 1), 1..2);
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(word_at("abc", 9), 0..3);
    }

    #[test]
    fn shift_click_takes_the_range_and_a_click_toggles() {
        let order = [1, 2, 3, 4, 5];
        let mut m = Multi {
            selected: vec![2],
            last: Some(2),
            ..Multi::default()
        };
        toggle(&mut m, &order, 4, true);
        assert_eq!(m.selected, [2, 3, 4]);
        toggle(&mut m, &order, 3, false);
        assert_eq!(m.selected, [2, 4]);
        toggle(&mut m, &order, 5, false);
        assert_eq!(m.selected, [2, 4, 5]);
    }

    #[test]
    fn selection_stops_at_the_limit() {
        let order: Vec<u64> = (0..200).collect();
        let mut m = Multi {
            selected: (0..MAX_SELECTED as u64 - 1).collect(),
            last: Some(0),
            ..Multi::default()
        };
        // One more fits, the next is refused and says so; unticking still works.
        assert!(toggle(&mut m, &order, 150, false));
        assert_eq!(m.selected.len(), MAX_SELECTED);
        assert!(!toggle(&mut m, &order, 151, false));
        assert_eq!(m.selected.len(), MAX_SELECTED);
        assert!(toggle(&mut m, &order, 150, false));
        assert_eq!(m.selected.len(), MAX_SELECTED - 1);
        // A range stops at the limit.
        m.last = Some(150);
        assert!(!toggle(&mut m, &order, 190, true));
        assert_eq!(m.selected.len(), MAX_SELECTED);
    }
}
