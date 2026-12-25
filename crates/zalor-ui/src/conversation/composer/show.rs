//! Drawing the composer.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::components::button::Button;
use crate::tokens::space;
use zalor_model::StoredDraft;

impl Composer {
    /// Draws the composer for `conv`.
    #[allow(clippy::too_many_lines)] // one pass: keys, chips, toolbar, input, popup, send
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<ComposerOutput> {
        crate::e2ee::set_search_line(ui.ctx(), !state.may_look_up(conv));
        let mut out = Vec::new();
        self.picker = None;
        if self.notice_for.as_ref() != Some(conv) {
            self.notice = None;
            self.notice_for = Some(conv.clone());
        }
        // A picture that waited on the web went into another chat than the one it came in.
        if let Some(from) = ui.data_mut(|d| d.remove_temp::<ConvId>(crate::front::pasted_from()))
            && &from != conv
        {
            let name = state
                .conversation(&from)
                .filter(|_| !state.is_hidden(&from))
                .map(|c| crate::describe::name(&c.name));
            self.notice = Some(match name {
                Some(name) => tf("composer.paste_from", &[("name", &name)]),
                None => t("composer.paste_from_other").to_owned(),
            });
        }
        let top = ui.cursor().top();
        let group = state
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group);
        if group {
            out.push(ComposerOutput::Request(Request::Members(conv.clone())));
            if !state.may(conv, Action::SendMessage) {
                // What waited for this chat can still be seen and dropped.
                let mut queued = Vec::new();
                self.outbox.show(ui, state, conv, false, &mut queued);
                out.extend(queued.into_iter().map(ComposerOutput::Outbox));
                if picture_pasted(ui) {
                    self.notice = Some(t("composer.paste_locked").to_owned());
                }
                if let Some(text) = &self.notice {
                    ui.label(egui::RichText::new(text).small());
                }
                // Only the owner and admins send here: the official composer gives way to a
                // notice (`STR_LOCK_SEND_MESSAGE_MESSAGE_FULL`).
                send_locked(ui);
                return out;
            }
        }
        // A recording belongs to the conversation it started in: elsewhere the microphone is
        // released, and the recording waits there.
        if self.voice.is_live() && !self.voice.is_active(conv) {
            self.voice.hold();
        }
        if self.voice.is_active(conv) {
            self.recording_shown = true;
            match self.voice.show(ui) {
                crate::voice_rec::Outcome::Recording => {}
                crate::voice_rec::Outcome::Send(r) => out.push(ComposerOutput::Voice(r)),
                crate::voice_rec::Outcome::Dropped(why) => self.notice = why,
            }
            if picture_pasted(ui) {
                self.notice = Some(t("composer.paste_recording").to_owned());
            }
            if let Some(text) = self.notice.clone() {
                ui.label(egui::RichText::new(text).small());
            }
            return out;
        }
        let id = input_id();
        let ctx = ui.ctx().clone();
        self.persist
            .fill(&mut self.drafts, state, conv, &mut self.next_image);
        if let Some(older) = state.draft(conv).and_then(|d| d.older.as_deref()) {
            match older_draft(ui, older) {
                Some(true) => {
                    let next = &mut self.next_image;
                    self.persist
                        .take_older(&mut self.drafts, older, conv, next, &mut out);
                    out.push(ComposerOutput::DropOlderDraft(conv.clone()));
                }
                Some(false) => out.push(ComposerOutput::DropOlderDraft(conv.clone())),
                None => {}
            }
        }
        if !self.drafts.contains_key(conv) {
            self.drop_blank_drafts();
        }
        let draft = self.drafts.entry(conv.clone()).or_default();
        if state.drafts_loaded() {
            apply_prefill(&ctx, conv, draft);
        }
        // A queued text taken back for editing.
        if let Some((text, quote)) = state.taken_back(conv) {
            if draft.text.trim().is_empty() {
                let attachments = std::mem::take(&mut draft.attachments);
                *draft = Draft::from_rich(text, quote.cloned());
                draft.attachments = attachments;
            } else {
                // Typed meanwhile: both are kept.
                let end = draft.text.chars().count();
                draft.replace(end..end, &format!("\n{}", text.text));
            }
            out.push(ComposerOutput::Outbox(OutboxAction::Took));
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id));
        let te = TextEditState::load(&ctx, id);
        // A frame in which the input method wrote is one of composing too: the Enter that
        // ends a composition may come with it and never sends.
        let composing = te.as_ref().is_some_and(|s| s.preedit().is_some()) || ime_wrote(ui);
        let n = draft.text.chars().count();
        let sel = te
            .as_ref()
            .and_then(|s| s.cursor.char_range())
            .map_or(n..n, |r| {
                let [a, b] = r.sorted_cursors();
                a.index.0.min(n)..b.index.0.min(n)
            });
        if self.last_sel.as_ref().is_some_and(|l| *l != sel) {
            draft.caret_moved();
        }
        if focused {
            self.held = Some((conv.clone(), sel.clone()));
        }
        // What the toolbar, its menus and the format bar act on.
        let target = match &self.held {
            Some((c, held)) if !focused && c == conv => held.start.min(n)..held.end.min(n),
            _ => sel.clone(),
        };
        self.emoji.load(&ctx);
        let format_was_open = self.format;

        // Suggestions for what the caret is typing.
        let raw = (focused && !composing && sel.is_empty())
            .then(|| suggest::trigger(&draft.text, sel.end, draft.mentions(), group))
            .flatten()
            .filter(|t| t.kind != TriggerKind::Mention || suggest_mentions(ui.ctx()));
        // A composition hides the trigger for a moment; it does not undo an Escape.
        if raw.is_none() && !composing {
            self.dismissed = None;
        }
        let mut cmd = command::parse(&draft.text).map(|(k, q)| (k, q.to_owned()));
        if cmd.is_none() {
            self.command_dismissed = false;
        } else if self.command_dismissed {
            cmd = None;
        }
        let trig = raw
            .filter(|t| self.dismissed != Some(t.range.start))
            .filter(|_| cmd.is_none());
        let candidates: Vec<Candidate> = match &trig {
            Some(t) if t.kind == TriggerKind::Mention => {
                let mut list = if t.range.start == 0 {
                    command::candidates(&t.query)
                } else {
                    Vec::new()
                };
                if group {
                    list.extend(suggest::mention_candidates(state, conv, &t.query));
                }
                list
            }
            Some(t) if t.kind == TriggerKind::Emoji => {
                let vietnamese = crate::i18n::language() == crate::i18n::Lang::Vi;
                suggest::emoji_candidates(&t.query, &self.emoji.recent, vietnamese)
            }
            Some(t) => {
                out.push(ComposerOutput::Request(Request::QuickMessages));
                suggest::quick_candidates(state, &t.query)
            }
            None => Vec::new(),
        };
        let trig = trig.filter(|t| t.kind != TriggerKind::Emoji || !candidates.is_empty());
        self.suggestion = self.suggestion.min(candidates.len().saturating_sub(1));

        // Stickers for the typed text (sticker_suggest.rs): Tab, Enter and Escape are its too.
        let shown = if trig.is_none() && cmd.is_none() {
            self.sticker_suggest
                .update(&ctx, state, &draft.text, &mut out)
        } else {
            None
        };
        let suggest_pick = match &shown {
            Some(shown) if focused && !composing => {
                self.sticker_suggest.keys(ui, &draft.text, shown)
            }
            _ => None,
        };

        // Keys the text edit must not see.
        let mut send = false;
        let mut command_enter = false;
        let mut accept = None;
        let sheet_mode = sheet_paste::mode(&ctx);
        let mut new_caret = self.sheet.show(&ctx, conv, draft, &mut self.next_image);
        let enter_sends = crate::chat_prefs::get(&ctx).enter_sends;
        // A picture pasted on the sticker maker is for it.
        #[cfg(not(target_arch = "wasm32"))]
        let making_sticker = crate::sticker_maker::is_open(&ctx);
        #[cfg(target_arch = "wasm32")]
        let making_sticker = false;
        let mut tool = None;
        if focused && !composing {
            ui.input_mut(|i| {
                crate::writing::typing::clean_paste_events(i);
                if take_key(i, Modifiers::COMMAND, Key::Semicolon) {
                    tool = Some(writing::Tool::Library);
                }
                if trig.is_none()
                    && self.writing.offering()
                    && take_key(i, Modifiers::NONE, Key::Escape)
                {
                    self.writing.dismiss_offers();
                }
                if let Some(image) = self.sheet.intercept(i, sheet_mode, conv, &sel) {
                    self.next_image += 1;
                    draft.attachments.push(PastedImage {
                        id: self.next_image,
                        image,
                    });
                }
                if trig.is_some() && !candidates.is_empty() {
                    if take_key(i, Modifiers::NONE, Key::ArrowDown) {
                        self.suggestion = (self.suggestion + 1) % candidates.len();
                    }
                    if take_key(i, Modifiers::NONE, Key::ArrowUp) {
                        self.suggestion =
                            (self.suggestion + candidates.len() - 1) % candidates.len();
                    }
                    if take_key(i, Modifiers::NONE, Key::Enter)
                        || take_key(i, Modifiers::NONE, Key::Tab)
                    {
                        accept = Some(self.suggestion);
                    }
                }
                if let Some(t) = &trig
                    && take_key(i, Modifiers::NONE, Key::Escape)
                {
                    self.dismissed = Some(t.range.start);
                }
                if cmd.is_some() && take_key(i, Modifiers::NONE, Key::Escape) {
                    self.command_dismissed = true;
                }
                // With "Enter sends" off, Enter is the text edit's new line and Ctrl+Enter
                // sends.
                let send_key = if enter_sends || cmd.is_some() {
                    Modifiers::NONE
                } else {
                    Modifiers::COMMAND
                };
                if accept.is_none() && take_key(i, send_key, Key::Enter) {
                    // In a command Enter picks a result; the command itself is not sent.
                    if cmd.is_some() {
                        command_enter = true;
                    } else {
                        send = true;
                    }
                }
                let undo_redo = if take_key(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || take_key(i, Modifiers::COMMAND, Key::Y)
                {
                    Some(draft.redo())
                } else if take_key(i, Modifiers::COMMAND, Key::Z) {
                    Some(draft.undo())
                } else {
                    None
                };
                if undo_redo == Some(true) {
                    let end = draft.text.chars().count();
                    new_caret = Some(end);
                }
                for (key, what) in [
                    (Key::B, Toggle::Bold),
                    (Key::I, Toggle::Italic),
                    (Key::U, Toggle::Underline),
                ] {
                    if take_key(i, Modifiers::COMMAND, key) {
                        draft.toggle(sel.clone(), what);
                    }
                }
                if take_key(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::X) {
                    draft.toggle(sel.clone(), Toggle::Strike);
                }
                let on_list = draft.list_of(&sel).is_some()
                    || draft
                        .line_styles()
                        .get(draft.lines_of(&sel).start)
                        .is_some_and(|l| l.indent > 0);
                if (self.format || on_list) && accept.is_none() {
                    if take_key(i, Modifiers::SHIFT, Key::Tab) {
                        draft.indent(&sel, -1);
                    } else if take_key(i, Modifiers::NONE, Key::Tab) {
                        draft.indent(&sel, 1);
                    }
                }
            });
        }
        // A pasted picture becomes a chip of this chat, with or without the keyboard here, and
        // leaves only with "Send" or Enter.
        if !making_sticker && crate::attach::input_reaches_chat(&ctx) {
            let pictures: Vec<_> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::PasteImage(image) => Some(Arc::clone(image)),
                        _ => None,
                    })
                    .collect()
            });
            if !pictures.is_empty() && !focused {
                ctx.memory_mut(|m| m.request_focus(super::input_id()));
            }
            for image in pictures {
                self.next_image += 1;
                draft.attachments.push(PastedImage {
                    id: self.next_image,
                    image,
                });
            }
        }
        if let (Some(k), Some(t)) = (accept, &trig)
            && let Some(c) = candidates.get(k)
        {
            new_caret = Some(match t.kind {
                TriggerKind::Mention if c.id.starts_with("cmd_") => {
                    draft.replace(t.range.clone(), &format!("@{} ", c.name))
                }
                TriggerKind::Mention => {
                    draft.insert_mention(t.range.clone(), &c.name, &c.id, c.kind)
                }
                TriggerKind::Quick => {
                    writing::insert_quick(&ctx, state, conv, draft, t.range.clone(), &c.detail)
                }
                TriggerKind::Emoji => {
                    self.emoji.used(&c.name);
                    draft.replace(t.range.clone(), &c.name)
                }
            });
        }

        let p = crate::theme::palette(ui);
        let mut queued = Vec::new();
        self.outbox
            .show(ui, state, conv, draft.is_empty(), &mut queued);
        out.extend(queued.into_iter().map(ComposerOutput::Outbox));
        quote_chip(ui, state, draft);
        self.writing.line(ui, state, conv);
        urgency::chip(ui, state, conv, &mut out);
        if link_preview::show(ui, state, conv) {
            out.push(ComposerOutput::CloseLink);
        }
        if let Some(edit) = attachment_chips(ui, conv, draft) {
            out.push(ComposerOutput::Action(edit));
        }
        // Uploads in flight (photos, files, screenshots), with their cancel buttons.
        if let Some(cancel) = crate::attach::chips(ui, state, conv) {
            out.push(ComposerOutput::Dispatch(cancel));
        }
        let mut actions = Vec::new();
        let mut sticker = None;
        let mut quick_pick = None;
        let mut manage_quick = false;
        let mut emoji: Option<String> = None;
        let mut record = false;
        toolbar::Toolbar {
            format_open: &mut self.format,
            stickers: &mut self.stickers,
            picker: &mut self.emoji,
            emoji: &mut emoji,
            actions: &mut actions,
            sticker: &mut sticker,
            out: &mut out,
            quick_pick: &mut quick_pick,
            manage_quick: &mut manage_quick,
            record: &mut record,
            writing: &mut tool,
        }
        .show(ui, state, conv, group);
        if manage_quick {
            self.quick_manager.open(state);
            quick_manager::request(&mut out);
        }
        // "Voice message" on the bar of an unanswered call.
        let asked = ui
            .ctx()
            .data_mut(|d| d.get_temp::<ConvId>(voice_request_id()));
        if asked.as_ref() == Some(conv) {
            ui.ctx()
                .data_mut(|d| d.remove::<ConvId>(voice_request_id()));
            record = true;
        }
        if record {
            // The toolbar's microphone button: open the microphone (the official client has no
            // recorder; docs/re/message-actions.md §8).
            let started = self.voice.start(conv);
            voice_started(&mut self.recording_shown, &mut self.notice, started);
        }
        if let Some(text) = quick_pick {
            new_caret = Some(writing::insert_quick(
                &ctx,
                state,
                conv,
                draft,
                target.clone(),
                &text,
            ));
        }
        // The focus goes back after the input is drawn: before, the input takes this frame's
        // click as one elsewhere and gives it up again.
        // Also over any selection, without being opened.
        // Not over the text an input method is still composing, which may show as selected.
        let bar = self.format || (!target.is_empty() && !composing);
        let formatted = bar && format::bar(ui, draft, &target);
        // Opening the bar over a selection keeps the selection too.
        let opened = self.format && !format_was_open && !target.is_empty();

        // The input row.
        let suggesting = trig.is_some() || cmd.is_some();
        // Where Tab is not for a suggestion, a sticker or a list's indent, it leaves the box.
        let takes_tab = suggesting
            || shown.is_some()
            || self.format
            || draft.list_of(&sel).is_some()
            || draft
                .line_styles()
                .get(draft.lines_of(&sel).start)
                .is_some_and(|l| l.indent > 0);
        let old = draft.text.clone();
        let mut like = false;
        let mut input_rect = ui.available_rect_before_wrap();
        ui.horizontal(|ui| {
            // Right of the input: the emoji and the like (or send) button, `space::XS` apart.
            let side = input_mode::target(ui.ctx(), size::CONTROL);
            let margin = if input_mode::is_touch(ui.ctx()) {
                SEND_MARGIN.1
            } else {
                SEND_MARGIN.0
            };
            let buttons = 2.0 * side + space::XS + margin + space::M;
            let max_lines = match HeightClass::for_height(ui.ctx().content_rect().height()) {
                HeightClass::Short => MAX_LINES_SHORT,
                HeightClass::Regular => MAX_LINES,
            };
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(space::M);
            let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
            let styles = draft.styles().to_vec();
            let lines = draft.line_styles().to_vec();
            let mentions = draft.mentions().to_vec();
            let conv_name = state.conversation(conv).map_or("", |c| c.name.as_str());
            // A conversation with disappearing messages says so (`STR_SEND_TTL_TO`).
            let hint = if state.conv_ttl(conv) > 0 {
                t("vanish.send_to").to_owned()
            } else {
                tf(
                    if group {
                        "composer.hint_mention"
                    } else {
                        "composer.hint"
                    },
                    &[("name", conv_name)],
                )
            };
            // One line, cut: a wrapped placeholder would be taller than the empty field.
            let mut hint = egui::text::LayoutJob::simple_singleline(
                hint,
                crate::theme::regular(FONT),
                egui::Color32::PLACEHOLDER,
            );
            let inside = ui.available_width() - buttons - 2.0 * f32::from(pad::XS);
            hint.wrap = egui::text::TextWrapping::truncate_at_width(inside.max(20.0));
            let cut = ui.fonts_mut(|f| f.layout_job(hint));
            let hint: String = cut
                .rows
                .first()
                .map(|row| row.glyphs.iter().map(|g| g.chr).collect())
                .unwrap_or_default();
            // With the toolbar over it, never much more than half of the window (which the
            // keyboard has already made short), whatever the text size.
            let pads = f32::from(INPUT_PAD_TOP + INPUT_PAD_BOTTOM);
            let half = ui.ctx().content_rect().height() / 2.0 - 2.0 * side;
            let tallest = (max_lines * row_height + pads).min(half.max(row_height + pads));
            // The row this is in is one line tall, so the input would never grow past that: it
            // is given the height its text had, up to the tallest.
            let grown = id.with("grown");
            let had: f32 = ui.data(|d| d.get_temp(grown)).unwrap_or(INPUT_HEIGHT);
            let scrolled = egui::ScrollArea::vertical()
                .id_salt("zalor-composer-scroll")
                .content_margin(egui::Margin::ZERO)
                .min_scrolled_height(had.min(tallest).max(INPUT_HEIGHT))
                .max_height(tallest)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, wrap: f32| {
                        let job = styled::editor_job(
                            buf.as_str(),
                            &styles,
                            &lines,
                            &mentions,
                            FONT,
                            p.text,
                            p.primary,
                            wrap,
                        );
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    TextEdit::multiline(&mut draft.text)
                        .id(id)
                        .hint_text(hint)
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: pad::XS,
                            right: pad::XS,
                            top: INPUT_PAD_TOP,
                            bottom: INPUT_PAD_BOTTOM,
                        }))
                        .min_size(egui::vec2(0.0, INPUT_HEIGHT))
                        .font(crate::theme::regular(FONT))
                        .desired_rows(1)
                        .event_filter(egui::EventFilter {
                            tab: takes_tab,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            // Escape closes the suggestions instead of leaving the input.
                            escape: suggesting || shown.is_some() || self.writing.offering(),
                        })
                        .desired_width(ui.available_width() - buttons)
                        .layouter(&mut layouter)
                        .show(ui)
                });
            let has = scrolled.content_size.y;
            if (has - had).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(grown, has));
                ui.ctx().request_repaint();
            }
            let output = scrolled.inner;
            crate::keyboard::set(&output.response, crate::keyboard::Kind::Message);
            let mut ops = Vec::new();
            writing::spelling(ui, state, conv, &output, draft, id, &mut ops);
            out.extend(ops.into_iter().map(ComposerOutput::Writing));
            crate::emoji_art::paint(ui.painter(), &output.galley, output.galley_pos, p.text);
            styled::paint_markers(
                ui.painter(),
                &output.galley,
                output.galley_pos,
                &lines,
                FONT,
                p.text_secondary,
            );
            input_rect = output.response.rect;
            // Centred in the first line's row; they stay at the bottom as the input grows.
            let row = ui.min_rect();
            // The message field has no box, and is focused most of the time: in place of the
            // fields' ring, the rule above it takes the accent colour.
            if output.response.has_focus() {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    row.min.y - 0.5,
                    egui::Stroke::new(1.0, p.primary),
                );
            }
            let strip = egui::Rect::from_min_max(
                egui::pos2(ui.max_rect().right() - buttons, row.min.y),
                egui::pos2(
                    ui.max_rect().right() - margin,
                    row.max.y - (INPUT_HEIGHT - side) / 2.0,
                ),
            );
            // Left to right, so that Tab reaches the "like" button last: an Enter after a
            // Tab from the empty box opens the emoji picker and sends nothing.
            let mut strip_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(strip)
                    .layout(egui::Layout::left_to_right(egui::Align::Max)),
            );
            let ui = &mut strip_ui;
            ui.spacing_mut().item_spacing.x = space::XS;
            ui.add_space((strip.width() - 2.0 * side - space::XS).max(0.0));
            let button = IconButton::new(crate::icons::SMILEY, t("composer.emoji"))
                .thin(25.0)
                .show(ui);
            if button.clicked() {
                self.emoji.tab = crate::emoji_picker::Tab::Emoji;
            }
            let empty = draft.is_empty();
            let liked = if empty {
                like_button(ui, t("composer.like"))
            } else {
                IconButton::new(crate::icons::PAPER_PLANE_RIGHT, t("composer.send_tip"))
                    .color(Some(p.primary))
                    .show(ui)
            };
            if !empty {
                liked.context_menu(|ui| {
                    for (what, label) in [
                        (writing::Tool::Later, "writing.send_later"),
                        (writing::Tool::Editor, "writing.editor_title"),
                    ] {
                        if ui.button(t(label)).clicked() {
                            tool = Some(what);
                            ui.close();
                        }
                    }
                });
            }
            if crate::front::one_press(&liked) || (!empty && liked.clicked()) {
                if empty {
                    like = true;
                } else if cmd.is_some() {
                    command_enter = true;
                } else {
                    send = true;
                }
                output.response.request_focus();
            }
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .align(egui::RectAlign::TOP_END)
                .show(|ui| {
                    let chosen = panel::show(ui, &mut self.emoji, &mut self.stickers, state);
                    out.extend(chosen.requests.into_iter().map(ComposerOutput::Request));
                    if chosen.sticker.is_some() {
                        sticker = chosen.sticker;
                        ui.close();
                    }
                    if let Some(g) = chosen.gif {
                        out.push(ComposerOutput::Gif(g));
                        ui.close();
                    }
                    if chosen.emoji.is_some() {
                        emoji = chosen.emoji;
                    }
                });
        });

        if formatted || opened {
            let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
            s.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(target.start),
                CCursor::new(target.end),
            )));
            s.store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }

        // Bring styles and mentions in step with what the text edit did.
        if let SyncOutcome::Rewritten { cursor } = draft.sync(&old) {
            new_caret = Some(cursor);
        }
        if let Some(caret) = writing::continue_list(&ctx, id, &old, draft) {
            new_caret = Some(caret);
        }
        // Emoji for the typed word, where nothing else is offered.
        let at_caret = (focused && !composing && !suggesting && shown.is_none() && sel.is_empty())
            .then(|| {
                TextEditState::load(&ctx, id)
                    .filter(|s| s.preedit().is_none())
                    .and_then(|s| s.cursor.char_range())
                    .map(|r| r.primary.index.0)
            })
            .flatten();
        if let Some(e) = self.writing.offers(
            ui,
            &draft.text,
            at_caret,
            &self.emoji.recent,
            egui::pos2(input_rect.right(), top),
        ) {
            let at = at_caret.unwrap_or_else(|| draft.text.chars().count());
            let gap = if draft.text.chars().nth(at.wrapping_sub(1)) == Some(' ') {
                ""
            } else {
                " "
            };
            new_caret = Some(draft.replace(at..at, &format!("{gap}{e}")));
            self.emoji.used(e);
            self.writing.dismiss_offers();
        }
        if let Some(tool) = tool {
            self.writing.run(tool, state, conv, draft);
        }
        if self.writing.wants_send(conv) {
            send = true;
        }
        if let Some(e) = emoji {
            let at = TextEditState::load(&ctx, id)
                .and_then(|s| s.cursor.char_range())
                .map_or(draft.text.chars().count(), |r| r.primary.index.0);
            let e = spaced(&draft.text, at, &e);
            new_caret = Some(draft.replace(at..at, &e));
        }
        if let Some(caret) = new_caret {
            let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
            s.cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
            s.store(&ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        self.last_sel = TextEditState::load(&ctx, id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| {
                let [a, b] = r.sorted_cursors();
                a.index.0..b.index.0
            });

        // The suggestion popup above the input.
        if let Some(trigger) = &trig
            && accept.is_none()
        {
            let title = match trigger.kind {
                TriggerKind::Mention => t("composer.mention"),
                TriggerKind::Quick => t("composer.quick_messages"),
                TriggerKind::Emoji => t("composer.emoji"),
            };
            let width = input_rect.width().clamp(220.0, 360.0);
            if let Some(k) = suggest::popup(
                ui,
                state,
                input_rect.left_top(),
                width,
                title,
                &candidates,
                &mut self.suggestion,
            ) && let Some(c) = candidates.get(k)
            {
                let caret = match trigger.kind {
                    TriggerKind::Mention if c.id.starts_with("cmd_") => {
                        draft.replace(trigger.range.clone(), &format!("@{} ", c.name))
                    }
                    TriggerKind::Mention => {
                        draft.insert_mention(trigger.range.clone(), &c.name, &c.id, c.kind)
                    }
                    TriggerKind::Quick => writing::insert_quick(
                        &ctx,
                        state,
                        conv,
                        draft,
                        trigger.range.clone(),
                        &c.detail,
                    ),
                    TriggerKind::Emoji => {
                        self.emoji.used(&c.name);
                        draft.replace(trigger.range.clone(), &c.name)
                    }
                };
                let mut s = TextEditState::load(&ctx, id).unwrap_or_default();
                s.cursor
                    .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
                s.store(&ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }

        if let Some((kind, query)) = &cmd {
            let mut requests = Vec::new();
            let pick = self.command.show(
                ui,
                state,
                conv,
                input_rect,
                (*kind, query),
                command_enter,
                &mut requests,
            );
            out.extend(requests.into_iter().map(ComposerOutput::Request));
            if let Some(pick) = pick {
                match pick {
                    command::Pick::Gif(g) => out.push(ComposerOutput::Gif(g)),
                    command::Pick::Sticker(s) => sticker = Some(s),
                }
                let n = draft.text.chars().count();
                draft.replace(0..n, "");
            }
        }

        if let Some(shown) = &shown {
            let clicked = self.sticker_suggest.show(ui, state, input_rect, shown);
            if let Some(s) = clicked.or(suggest_pick) {
                // Sending a suggestion clears the input (`_clearBoxChatAndClosePopup`).
                self.stickers.suggested(&shown.keyword);
                sticker = Some(s);
                let n = draft.text.chars().count();
                draft.replace(0..n, "");
            }
        }

        let picker = if let Some(t) = &trig {
            Some(OpenPicker::Trigger(t.range.start))
        } else if cmd.is_some() {
            Some(OpenPicker::Command)
        } else {
            shown.map(|_| OpenPicker::Stickers(draft.text.clone()))
        };
        self.picker = picker.map(|p| (conv.clone(), p));

        if let Some(text) = self.notice.clone() {
            let text = egui::RichText::new(text).small().color(p.text_secondary);
            chip_row(ui, |ui| {
                if close_button(ui, t("common.close")) {
                    self.notice = None;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(space::M);
                    ui.add(egui::Label::new(text).wrap());
                });
            });
        }

        self.quick_manager.show(ui, state, &mut out);
        // Tell the link preview when the text changed (a paste is a change with a paste event).
        if self.link_seen.get(conv).map_or("", String::as_str) != draft.text {
            let pasted = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            self.link_seen.insert(conv.clone(), draft.text.clone());
            out.push(ComposerOutput::LinkText {
                text: draft.text.clone(),
                pasted,
                has_quote: draft.quote.is_some(),
            });
        }
        out.extend(actions.into_iter().map(ComposerOutput::Action));
        if let Some(s) = sticker {
            out.push(ComposerOutput::Sticker(s, self.stickers.take_source()));
        }
        if send && !draft.is_empty() && self.writing.holds_send(&ctx, state, conv, draft) {
            send = false;
        }
        if like {
            out.push(ComposerOutput::Send {
                text: RichText::plain("👍"),
                quote: draft.quote.take(),
            });
        } else if send && !draft.is_empty() {
            let (text, quote, images) = draft.take();
            self.notice = None;
            self.last_sel = None;
            self.held = None;
            if !text.text.trim().is_empty() {
                out.push(ComposerOutput::Send { text, quote });
            }
            if !images.is_empty() {
                out.push(ComposerOutput::Action(ComposerAction::SendImages(images)));
            }
        }
        self.writing
            .windows(&ctx, state, conv, draft, crate::time_fmt::now(), &mut out);
        let now = ui.input(|i| i.time);
        self.persist.track(&ctx, &self.drafts, conv, now, &mut out);
        self.emoji.store(&ctx);
        out
    }
}

/// The offer of a draft that could be opened only after this input was in use. `Some(true)` to
/// add it to the message, `Some(false)` to discard it.
fn older_draft(ui: &mut Ui, older: &StoredDraft) -> Option<bool> {
    let mut choice = None;
    let words = older.text.text.trim().replace('\n', " ");
    crate::components::note::muted(ui, t("composer.older_draft"));
    if !words.is_empty() {
        ui.add(egui::Label::new(words).truncate());
    }
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("composer.older_add"))
            .show(ui)
            .clicked()
        {
            choice = Some(true);
        }
        if Button::text(t("composer.older_drop")).show(ui).clicked() {
            choice = Some(false);
        }
    });
    choice
}

/// Whether the input method composed or committed text this frame.
pub(super) fn ime_wrote(ui: &Ui) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Ime(egui::ImeEvent::Preedit { .. } | egui::ImeEvent::Commit(_))
            )
        })
    })
}

/// A picture was pasted and it is this box that would have taken it.
fn picture_pasted(ui: &Ui) -> bool {
    crate::attach::input_reaches_chat(ui.ctx())
        && ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::PasteImage(_)))
        })
}
