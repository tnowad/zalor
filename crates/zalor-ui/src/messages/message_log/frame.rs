//! One frame of the log: build the rows, place the scroll area, paint what is visible.

use super::FLASH_SECS;
#[cfg(test)]
use super::FrameInfo;
use super::LogAction;
use super::MessageLog;
use super::STICKY_SECS;
use super::TAP_SLOP;
use super::blocks::MAX_POLL_FETCHES;
use super::blocks::latest_poll_messages;
use super::bubble::fold_id;
use super::guard::{BROKEN_HEIGHT, paint_guarded, try_layout};
use super::header::paint_header;
use super::hover::paint_react_buttons;
use super::metrics::BOTTOM_PAD;
use super::metrics::LOAD_OLDER_WITHIN;
use super::metrics::MAX_CACHED_HEIGHTS;
use super::notice::expand_id;
use super::notice::gap_id;
use super::notice::status_id;
use super::rows::Rows;
use super::scroll::finger_scrolls;
use super::scroll::hand_drag_to_log;
use super::scroll::measure_bottom;
use super::scroll::measure_some;
use super::scroll::paint_sticky_day;
use super::{highlight_id, seek_id};
use crate::group_tools::cards::PollAction;
use crate::input_mode;
use crate::log_extras as extras;
use crate::log_geometry::Anchor;
use crate::log_geometry::Geometry;
use crate::msg_select;
use crate::theme;
use crate::tokens::space;
use egui::CornerRadius;
use egui::Rect;
use egui::ScrollArea;
use egui::Ui;
use egui::Vec2;
use egui::vec2;
use zalor_model::ConvId;
use zalor_model::Message;
use zalor_model::State;
use zalor_model::group_tools::PollId;

impl MessageLog {
    #[expect(
        clippy::too_many_lines,
        reason = "one frame of the log: rows, scrolling, jumps and measuring"
    )]
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<LogAction> {
        let mut actions = Vec::new();
        msg_select::sync_conv(ui.ctx(), conv.as_str());
        msg_select::clear_on_press(ui.ctx());
        let Some(window) = state.messages(conv) else {
            ui.centered_and_justified(Ui::spinner);
            return actions;
        };
        if window.is_empty() && window.is_loading_older() {
            // No blank frame, and no "beginning of conversation" before the page arrives.
            ui.centered_and_justified(Ui::spinner);
            return actions;
        }
        let is_group = state
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group);
        let width = ui.available_width();
        let messages: Vec<&Message> = window.iter().collect();

        let scale = crate::chat_prefs::message_scale(ui.ctx()).to_bits();
        if self.heights_scale != scale {
            self.heights_scale = scale;
            self.heights.clear();
            self.rows = None;
        }
        if self.heights.len() > MAX_CACHED_HEIGHTS {
            self.heights.clear();
        }
        // Rows that follow the group board (live polls) or the widget documents that have arrived
        // are measured again when it changes.
        let board = state
            .group_tools()
            .rev()
            .wrapping_add(crate::widget_card::revision() << 40)
            .wrapping_add(self.expanded_rev << 52)
            .wrapping_add(state.voice_text_rev() << 24)
            .wrapping_add(state.gaps_closed() << 40);
        let divider = state.first_unread(conv);
        let ranges = state.verified_ranges(conv);
        // A switch of the input mode waits for a fling to end, as measuring does.
        let touch = match &self.rows {
            Some(rows)
                if finger_scrolls(ui.ctx(), self.views.get(conv).and_then(|v| v.scroll_id)) =>
            {
                rows.touch
            }
            _ => input_mode::is_touch(ui.ctx()),
        };
        let density = crate::look::density(ui.ctx());
        if !self.rows.as_ref().is_some_and(|r| {
            r.is_for(
                conv, window, is_group, width, board, divider, ranges, touch, density,
            )
        }) {
            let holes: Vec<(u64, bool)> = state
                .history_gaps(conv)
                .into_iter()
                .map(|(uid, msg)| (uid, state.gap_closed(conv, &msg)))
                .collect();
            self.rows = Some(Rows::build(
                conv,
                window,
                &messages,
                is_group,
                width,
                board,
                divider,
                &holes,
                ranges.to_vec(),
                touch,
                density,
                &|m| state.not_encrypted(m.server_id.as_ref(), &m.body),
                &self.expanded,
                &self.heights,
            ));
        }
        // The card under a poll's newest notice needs the poll: ask for the ones the board does
        // not have (PC fetches `poll/detail` when the message renders), the newest first.
        let mut due: Vec<(PollId, usize)> = latest_poll_messages(&messages).into_iter().collect();
        due.sort_by_key(|&(_, at)| std::cmp::Reverse(at));
        for (id, _) in due.into_iter().take(MAX_POLL_FETCHES) {
            if state.group_tools().find_poll(id).is_none() && self.asked_polls.insert(id) {
                actions.push(LogAction::Poll {
                    poll: id,
                    action: PollAction::Load,
                });
            }
        }
        let Some(rows) = self.rows.as_mut() else {
            return actions;
        };
        let viewport_height = ui.available_height();
        if self.shown.as_ref() != Some(conv) {
            self.swipe.reset();
            self.to_unread = crate::chat_prefs::get(ui.ctx())
                .open_at_last_seen
                .then(|| conv.clone());
            // The conversation being left opens at its newest message next time, and offers
            // the place it was at.
            if let Some(old) = self.shown.replace(conv.clone())
                && let Some(v) = self.views.get_mut(&old)
                && std::mem::take(&mut v.far_up)
                && let Some(anchor) = v.anchor.take()
            {
                v.at_bottom = true;
                v.placed = false;
                let now = ui.input(|i| i.time);
                self.last_pos.leave(old, anchor, now);
            }
        }
        let restore = std::mem::take(&mut self.to_last_pos)
            .then(|| self.last_pos.take_offset(conv, &rows.geometry, &rows.uids))
            .flatten();
        let restore = restore.or_else(|| {
            let (_, id, delta) = self.resume.as_ref().filter(|r| r.0 == *conv)?;
            if rows.uids.is_empty() {
                return None;
            }
            // Past what the cache kept, the view stays at the newest.
            let uid = messages
                .iter()
                .find(|m| m.server_id.as_ref().is_some_and(|s| s.as_str() == id))
                .map(|m| m.uid);
            let row = uid.and_then(|uid| rows.uids.iter().position(|u| *u == uid));
            let offset = row.map(|row| (rows.geometry.top(row) + delta).max(0.0));
            self.resume = None;
            offset
        });
        let view = self.views.entry(conv.clone()).or_default();
        // The rows at the bottom are what a view at the bottom shows: measure them whatever the
        // budget, so their heights are exact before the first paint and nothing visible moves
        // when the estimates above them are replaced later.
        let mut changed = (view.at_bottom || !view.placed)
            && measure_bottom(
                ui,
                state,
                &messages,
                rows,
                &mut self.heights,
                width,
                viewport_height * 1.5,
            );
        // Not while a finger scrolls or its fling coasts: a new height above the view moves the
        // offset to keep the place, and a set offset overrides the drag and ends the fling.
        let scroll_id = view.scroll_id;
        if !finger_scrolls(ui.ctx(), scroll_id) {
            changed |= measure_some(ui, state, &messages, rows, &mut self.heights, width);
        }
        if changed {
            rows.geometry = Geometry::new(rows.header, rows.heights.iter().copied(), 0.0);
        }
        if !rows.all_measured() {
            // Keep measuring in the following frames.
            ui.ctx().request_repaint();
        }
        // Once, on the first frame that has rows.
        let unread_row = (self.to_unread.as_ref() == Some(conv) && !rows.uids.is_empty())
            .then(|| self.to_unread.take())
            .and(divider)
            .and_then(|uid| rows.uids.iter().position(|u| *u == uid));
        let geometry = &rows.geometry;
        let content_height = geometry.total_height() + BOTTOM_PAD;
        let bottom = (content_height - viewport_height).max(0.0);

        // A message the user just sent scrolls the log to the bottom even when it was
        // scrolled up; other new messages leave the view where it is.
        let newest = messages.last().map(|m| (m.uid, m.outgoing));
        let sent = newest.is_some_and(|(uid, outgoing)| {
            outgoing
                && self
                    .newest
                    .as_ref()
                    .is_some_and(|(c, before)| c == conv && *before != uid)
        }) || std::mem::take(&mut self.to_bottom);
        self.newest = newest.map(|(uid, _)| (conv.clone(), uid));

        let mut area = ScrollArea::vertical()
            .id_salt(("zalor-log", conv.as_str()))
            .stick_to_bottom(true)
            .auto_shrink(false);
        // Where the reader stays after a fold: put, or at the top of a message that shrank
        // above the view.
        let stay = self.folded.take().and_then(|uid| {
            let row = rows.uids.iter().position(|u| *u == uid)?;
            let folded = !self.expanded.contains(&uid);
            Some(if folded {
                view.last_offset.min(geometry.top(row))
            } else {
                view.last_offset
            })
        });
        if let Some(uid) = self.jump.take()
            && let Some(row) = rows.uids.iter().position(|u| *u == uid)
        {
            // A third of the way down the viewport, like the official client's jump.
            let offset = geometry.top(row) - ui.available_height() / 3.0;
            area = area
                .vertical_scroll_offset(offset.max(0.0))
                .stick_to_bottom(false);
            self.flash = Some((uid, ui.input(|i| i.time)));
        } else if let Some(by) = super::scroll::take_reveal(ui.ctx()) {
            area = area
                .vertical_scroll_offset((view.last_offset + by).clamp(0.0, bottom))
                .stick_to_bottom(false);
        } else if let Some(offset) = stay {
            area = area
                .vertical_scroll_offset(offset.min(bottom))
                .stick_to_bottom(false);
        } else if let Some(offset) = restore {
            area = area
                .vertical_scroll_offset(offset.min(bottom))
                .stick_to_bottom(false);
        } else if let Some(row) = unread_row.filter(|_| !sent) {
            area = area
                .vertical_scroll_offset(geometry.top(row).min(bottom))
                .stick_to_bottom(false);
        } else if sent
            || (!geometry.is_empty()
                && (!view.placed || view.at_bottom && !ui.input(egui::InputState::any_touches)))
        {
            // Not while a finger is down: a set offset wins over the drag that would leave the
            // bottom.
            area = area.vertical_scroll_offset(bottom);
        } else if let Some(anchor) = &view.anchor
            && let Some(offset) = anchor.correction(geometry, &rows.uids)
        {
            area = area.vertical_scroll_offset(offset);
        }
        // A message dragged sideways keeps the log still under it.
        let scroll_id = view.scroll_id;
        let swiped = self.swipe.update(ui, scroll_id);
        if let Some(uid) = swiped.reply {
            actions.push(LogAction::Reply(uid));
        }
        if let Some(offset) = swiped.hold {
            area = area
                .vertical_scroll_offset(offset)
                .stick_to_bottom(false)
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: egui::scroll_area::DragScroll::Never,
                    ..Default::default()
                });
        }
        let held = view.last_offset;
        let swipe = &mut self.swipe;
        let bursts = &mut self.bursts;
        let settled = view.placed;
        let now = ui.input(|i| i.time);
        let sticky_visible = view.scrolled_at.is_some_and(|at| now - at < STICKY_SECS);
        if sticky_visible {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(300));
        }
        let flash = self
            .flash
            .filter(|(_, at)| now - at < FLASH_SECS)
            .map(|(uid, at)| (uid, 1.0 - ((now - at) / FLASH_SECS) as f32));
        if flash.is_some() {
            ui.ctx().request_repaint();
        } else {
            self.flash = None;
        }

        ui.data_mut(|d| {
            d.insert_temp(highlight_id(), self.highlight.clone());
            d.insert_temp(seek_id(), self.seek);
        });
        // Visible rows measured while painting; applied after the anchor is taken from the
        // geometry this frame was painted with.
        let mut measured_now = Vec::new();
        #[cfg(test)]
        let mut painted = Vec::new();
        #[cfg(test)]
        let mut sticky_day = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_min_size(vec2(width, content_height));
            let origin = ui.max_rect().min;
            paint_header(
                ui,
                state,
                conv,
                window,
                Rect::from_min_size(origin, vec2(width, rows.header)),
            );
            let mut buttons = Vec::new();
            bursts.begin(ui, state, conv);
            for row in geometry.visible(viewport.min.y, viewport.max.y) {
                let rect = Rect::from_min_size(
                    origin + vec2(0.0, geometry.top(row)),
                    vec2(width, geometry.height(row)),
                );
                if rows.specs[row].hidden {
                    continue;
                }
                let m = messages[row];
                if let Some((_, strength)) = flash.filter(|(uid, _)| *uid == m.uid) {
                    let p = theme::palette(ui);
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::ZERO,
                        p.primary.gamma_multiply(0.18 * strength),
                    );
                }
                #[cfg(test)]
                painted.push(m.uid);
                let album = usize::from(rows.specs[row].album).max(1);
                let group = &messages[row..(row + album).min(messages.len())];
                swipe.begin(ui, rect, m, held);
                let layout = try_layout(ui, state, group, rows.specs[row], width);
                if !rows.measured[row] {
                    let height = layout
                        .as_ref()
                        .map_or(BROKEN_HEIGHT, super::layout::RowLayout::height);
                    measured_now.push((row, height));
                }
                actions.extend(paint_guarded(
                    ui,
                    state,
                    conv,
                    group,
                    rows.specs[row],
                    layout.as_ref(),
                    rect.translate(vec2(swipe.shift(ui, m.uid, rect), 0.0)),
                    &mut buttons,
                ));
            }
            // Under the buttons, which stay clickable through it.
            bursts.paint(ui, state, conv);
            paint_react_buttons(ui, &buttons, &mut actions);
            let shown = if sticky_visible {
                paint_sticky_day(ui, rows, origin, width, viewport.min.y)
            } else {
                None
            };
            #[cfg(test)]
            {
                sticky_day = shown;
            }
            #[cfg(not(test))]
            let _ = shown;
        });
        crate::components::scroll::note_glide(ui.ctx(), &output);

        if !self.finger_ready {
            hand_drag_to_log(ui, &output);
        }
        self.finger_ready =
            msg_select::touch_input(ui.ctx()) && ui.input(egui::InputState::has_touch_screen);
        crate::components::scroll::mark_list(ui, &output);
        msg_select::text_bar(ui.ctx(), state, &messages, output.inner_rect);
        msg_select::apply_click(ui.ctx(), &rows.uids);
        if !state.sharing_blocked(conv) {
            msg_select::copy_shortcut(ui.ctx());
        }
        if let Some(bar) = msg_select::action_bar(ui.ctx(), state, &messages, output.inner_rect) {
            actions.push(match bar {
                msg_select::BarAction::Forward(u) => LogAction::ForwardSelected(u),
                msg_select::BarAction::Recall(u) => LogAction::RecallSelected(u),
                msg_select::BarAction::Delete(u) => LogAction::DeleteSelected(u),
            });
        }

        // The painter of the match takes it.
        self.seek = ui
            .data_mut(|d| d.remove_temp::<Option<u64>>(seek_id()))
            .flatten();

        let folded: Vec<u64> = ui
            .data_mut(|d| d.remove_temp::<Vec<u64>>(expand_id()))
            .unwrap_or_default();
        if !folded.is_empty() {
            self.expanded.extend(folded);
            self.expanded_rev += 1;
            ui.ctx().request_repaint();
        }
        if let Some(uid) = ui
            .data_mut(|d| d.remove_temp::<Vec<u64>>(gap_id()))
            .and_then(|uids| uids.first().copied())
        {
            actions.push(LogAction::LoadGap(uid));
        }
        if let Some(uid) = ui.data_mut(|d| d.remove_temp::<u64>(fold_id())) {
            if !self.expanded.remove(&uid) {
                self.expanded.insert(uid);
            }
            self.expanded_rev += 1;
            self.folded = Some(uid);
        }
        let offset = output.state.clamped_offset().y;
        let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let view = self.views.entry(conv.clone()).or_default();
        // A finger resting on the bottom keeps the view there: what arrives meanwhile is
        // scrolled to when it lifts.
        let resting = ui.input(|i| {
            i.any_touches()
                && i.pointer
                    .press_origin()
                    .zip(i.pointer.latest_pos())
                    .is_some_and(|(from, at)| from.distance(at) < TAP_SLOP)
        });
        if swiped.hold.is_none() {
            view.at_bottom = offset >= max_offset - 1.0 || resting && view.at_bottom;
        }
        if view.placed && (offset - view.last_offset).abs() > 0.5 {
            view.scrolled_at = Some(now);
        }
        view.last_offset = offset;
        view.scroll_id = Some(output.id);
        view.far_up = crate::last_pos::is_far(max_offset - offset, viewport_height);
        view.anchor = Anchor::take(geometry, &rows.uids, offset);
        view.placed |= !geometry.is_empty();
        if view.at_bottom {
            view.seen_newest = messages.last().map(|m| m.uid);
        }
        if sent {
            self.last_pos.forget(conv);
        } else if self.last_pos.offer(conv, now) {
            if crate::last_pos::button(ui, output.inner_rect) {
                self.to_last_pos = true;
            }
            // Draws the jump, or the button's removal once its time is up.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            if self.to_last_pos {
                ui.ctx().request_repaint();
            }
        }
        // The floating buttons stand above the status pill where the lowest would be on it.
        let status = ui.data_mut(|d| {
            let painted = d.get_temp::<Rect>(status_id());
            d.remove::<Rect>(status_id());
            painted
        });
        let float_area = above_status(ui.ctx(), output.inner_rect, status);
        #[cfg(test)]
        let mut button = None;
        // The first frame's place is not yet the real one: nothing counts as seen on it.
        if settled {
            let shown: Vec<u64> = geometry
                .visible(offset, offset + viewport_height)
                .filter_map(|row| rows.uids.get(row).copied())
                .collect();
            let divider = divider.and_then(|uid| {
                let row = rows.uids.iter().position(|u| *u == uid)?;
                Some((uid, geometry.top(row) < offset))
            });
            let outcome = self.jumps.show(
                ui,
                float_area,
                &crate::jump_buttons::View {
                    conv,
                    targets: state.jump_targets(conv),
                    divider,
                    visible: &shown,
                    above_scroll_button: extras::scroll_button_visible(offset, max_offset),
                },
            );
            if let Some(uid) = outcome.jump {
                self.jump = Some(uid);
                ui.ctx().request_repaint();
            }
            if !outcome.seen_mentions.is_empty() || !outcome.seen_reactions.is_empty() {
                actions.push(LogAction::Seen {
                    mentions: outcome.seen_mentions,
                    reactions: outcome.seen_reactions,
                });
            }
        }
        if extras::scroll_button_visible(offset, max_offset) {
            let unread = extras::unread_below(&messages, view.seen_newest);
            #[cfg(test)]
            {
                button = Some(unread);
            }
            if extras::scroll_button(ui, float_area, unread) {
                self.to_bottom = true;
                ui.ctx().request_repaint();
            }
        }
        #[cfg(test)]
        {
            self.frame = FrameInfo {
                offset,
                max_offset,
                painted,
                button,
                sticky: sticky_day,
            };
        }
        // Do not page before this conversation has been shown for a frame: the area may not
        // have settled at the bottom yet (`settled`).
        let mut changed = false;
        for (row, height) in measured_now {
            changed |= rows.set_measured(row, height, &mut self.heights);
        }
        if changed {
            rows.geometry = Geometry::new(rows.header, rows.heights.iter().copied(), 0.0);
            ui.ctx().request_repaint();
        }
        if settled && offset < LOAD_OLDER_WITHIN && window.has_older() && !window.is_loading_older()
        {
            actions.push(LogAction::LoadOlder);
        }
        actions
    }
}

/// `log` as the floating buttons at its bottom right see it: ending higher where the lowest
/// of them would lie on the status pill `status`.
fn above_status(ctx: &egui::Context, log: Rect, status: Option<Rect>) -> Rect {
    let side = input_mode::target(ctx, extras::SCROLL_BUTTON);
    let inset = BUTTON_INSET + extras::SCROLL_BUTTON / 2.0;
    let lowest = Rect::from_center_size(log.max - Vec2::splat(inset), Vec2::splat(side));
    match status.filter(|pill| lowest.intersects(*pill)) {
        Some(pill) => log.with_max_y(pill.min.y - space::XXS + inset - side / 2.0),
        None => log,
    }
}

/// From the log's edges to the floating buttons (as `log_extras` and `jump_buttons` place them).
const BUTTON_INSET: f32 = 16.0;
