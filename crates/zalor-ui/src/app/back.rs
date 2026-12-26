//! What Back does (Android's key, the `BrowserBack` key, the browser's Back): it closes the
//! topmost thing that is open. [`UiApp::layers`] is the one list of those, so the depth the page
//! is told and what Back closes cannot disagree.

// Only Android and the web have a Back; the rest of the build still checks it.
#![cfg_attr(
    not(any(target_os = "android", target_arch = "wasm32", test)),
    allow(dead_code)
)]

use zalor_model::Session;

use super::UiApp;
use crate::rail::Section;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Back {
    /// A dialog or viewer is on top: it takes the key as Escape ([`escape_key`]).
    Escape,
    /// Something was closed.
    Done,
    /// Nothing left to close: leave the app.
    Leave,
}

/// Something Back closes, listed here from the topmost down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    /// A menu or popup, the emoji, sticker and GIF panel included.
    Menu,
    Dialog,
    /// The photo or video viewer.
    Viewer,
    /// A call's stage over the whole window: Back gives the window back, the call goes on.
    CallStage,
    /// The details drawer (a page of its own on a phone). Above the conversation's own modes:
    /// it covers them.
    Details,
    /// Mention, quick message and command lists, and suggested stickers.
    Picker,
    SelectText,
    MultiSelect,
    ChatSearch,
    /// The chat list's search, and picking several chats in it. Above the conversation while
    /// the list shows beside it, below it when the conversation covers the list.
    ListSearch,
    ListSelect,
    /// A voice message being recorded: Back asks before discarding it.
    Recording,
    Conversation,
    Notifications,
    /// Something open inside the gallery.
    Gallery,
    /// A tab other than Messages.
    Section,
}

/// An Escape that stands for Back. It is for what is on top only, so what lies under it reads
/// [`plain_escape`].
pub(crate) fn escape_key(pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::BrowserBack),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Whether Escape was pressed on a keyboard (not sent by Back).
pub(crate) fn plain_escape(input: &egui::InputState) -> bool {
    input.events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Key {
                key: egui::Key::Escape,
                physical_key,
                pressed: true,
                ..
            } if *physical_key != Some(egui::Key::BrowserBack)
        )
    })
}

impl UiApp {
    /// What is open, topmost first.
    pub(crate) fn layers(&self, ctx: &egui::Context) -> Vec<Layer> {
        // Behind the lock nothing moves: Back answers the lock screen's question, or leaves.
        if self.lock.is_locked() {
            #[cfg(any(target_os = "android", target_arch = "wasm32", test))]
            let asking = self.lock.asking_logout();
            #[cfg(not(any(target_os = "android", target_arch = "wasm32", test)))]
            let asking = false;
            return asking.then_some(Layer::Dialog).into_iter().collect();
        }
        let mut layers = Self::layers_over(ctx);
        self.layers_under(&mut layers, ctx, self.model.lock().state());
        layers
    }

    /// The dialogs, menus and viewers, which are over every screen.
    fn layers_over(ctx: &egui::Context) -> Vec<Layer> {
        let mut layers = Vec::new();
        let mut add = |open: bool, layer| {
            if open {
                layers.push(layer);
            }
        };
        add(egui::Popup::is_any_open(ctx), Layer::Menu);
        // The details drawer is a modal too, but has its own place.
        let drawer = egui::Id::unique("zalor-info-drawer");
        if ctx
            .memory(egui::Memory::top_modal_layer)
            .is_some_and(|l| l.id != drawer)
        {
            // One over another: each takes its own Back.
            for _ in 0..crate::modal::drawn(ctx).len().max(1) {
                add(true, Layer::Dialog);
            }
        }
        let viewer = crate::image_viewer::is_open(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let viewer = viewer || crate::video_viewer::is_open();
        add(viewer, Layer::Viewer);

        layers
    }

    /// What the signed-in screens have under those.
    fn layers_under(
        &self,
        layers: &mut Vec<Layer>,
        ctx: &egui::Context,
        state: &zalor_model::State,
    ) {
        let mut add = |open: bool, layer| {
            if open {
                layers.push(layer);
            }
        };
        // Nothing below shows behind the login screen.
        if !matches!(state.session(), Session::SignedIn(_)) {
            return;
        }
        let in_messages = matches!(
            self.section,
            Section::Messages | Section::Starred | Section::Todo
        );
        add(self.video.takes_window(state.call()), Layer::CallStage);
        // The list is in the left column, which a wide window may have folded away.
        let folded = self.prefs.sidebar_collapsed && !self.mode.single_pane();
        let list =
            self.section == Section::Messages && !self.noti_open && !self.catch_up_open && !folded;
        let searching = list && self.chat_list.search_open();
        let selecting = list && self.chat_list.selecting();
        let conversation = in_messages && state.active().is_some();
        let beside = conversation && !self.mode.single_pane();
        if let Some(conv) = state.active().filter(|_| in_messages) {
            let composer = self.conversation.composer();
            let text = crate::msg_select::text_mode(ctx);
            add(self.info_drawer, Layer::Details);
            add(composer.picker_open(conv), Layer::Picker);
            add(
                text.is_some_and(|(c, _)| c == conv.as_str()),
                Layer::SelectText,
            );
            add(
                crate::msg_select::multi_in(ctx, conv.as_str()),
                Layer::MultiSelect,
            );
            add(self.conversation.search_open(), Layer::ChatSearch);
            // Under the details drawer, which covers the list too.
            add(beside && searching, Layer::ListSearch);
            add(beside && selecting, Layer::ListSelect);
            add(composer.is_recording(conv), Layer::Recording);
            add(true, Layer::Conversation);
        }
        add(!beside && searching, Layer::ListSearch);
        add(!beside && selecting, Layer::ListSelect);
        add(
            (self.noti_open || self.catch_up_open)
                && !folded
                && matches!(self.section, Section::Messages | Section::Todo),
            Layer::Notifications,
        );
        let gallery = self.section == Section::Gallery && self.gallery.has_layer();
        add(gallery, Layer::Gallery);
        add(self.section != Section::Messages, Layer::Section);
    }

    /// What Back would close on a surface showing `conv`: what is open over or in that chat,
    /// never the chat itself or a page of the main window.
    pub(crate) fn surface_top(
        &self,
        ctx: &egui::Context,
        core: &mut crate::model::ModelCore,
        conv: &zalor_model::ConvId,
    ) -> Option<Layer> {
        let mut layers = Self::layers_over(ctx);
        let before = core.state_mut().swap_active(Some(conv.clone()));
        self.layers_under(&mut layers, ctx, core.state());
        core.state_mut().swap_active(before);
        layers
            .into_iter()
            // The call's stage is the main window's: closing it shows nothing here.
            .find(|layer| {
                !matches!(
                    layer,
                    Layer::Conversation | Layer::Section | Layer::CallStage
                )
            })
    }

    /// Back on a surface: closes `top`. True when it is to be given to what is open as Escape.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn surface_back(&mut self, ctx: &egui::Context, top: Layer) -> bool {
        self.close_layer(ctx, top) == Back::Escape
    }

    /// How many times [`Self::back`] can act before it returns [`Back::Leave`].
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn back_depth(&self, ctx: &egui::Context) -> u32 {
        u32::try_from(self.layers(ctx).len()).unwrap_or(u32::MAX)
    }

    /// A press of Escape on the keyboard goes to what is on top and to nothing under it.
    pub(crate) fn escape(&mut self, ctx: &egui::Context) {
        if !ctx.input(plain_escape) {
            return;
        }
        let Some(&top) = self.layers(ctx).first() else {
            return;
        };
        match top {
            // These read the key themselves. Sent on as Back's, so that the modes under
            // them, which read [`plain_escape`], leave it alone.
            Layer::Menu | Layer::Dialog | Layer::Viewer | Layer::Picker => ctx.input_mut(|i| {
                for event in &mut i.events {
                    if let egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key,
                        ..
                    } = event
                    {
                        *physical_key = Some(egui::Key::BrowserBack);
                    }
                }
            }),
            Layer::Details
            | Layer::SelectText
            | Layer::MultiSelect
            | Layer::ChatSearch
            | Layer::ListSearch
            | Layer::ListSelect
            | Layer::CallStage
            | Layer::Notifications
            | Layer::Gallery => {
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                self.back(ctx);
            }
            // A recording asks its own question; Escape does not leave a chat or a page.
            Layer::Recording | Layer::Conversation | Layer::Section => {}
        }
    }

    /// Closes the topmost layer.
    pub(crate) fn back(&mut self, ctx: &egui::Context) -> Back {
        if crate::diagnostics::device_check::take_back(ctx) {
            return Back::Done;
        }
        let Some(&top) = self.layers(ctx).first() else {
            return Back::Leave;
        };
        self.close_layer(ctx, top)
    }

    fn close_layer(&mut self, ctx: &egui::Context, top: Layer) -> Back {
        match top {
            Layer::Dialog | Layer::Viewer => return Back::Escape,
            Layer::Menu => egui::Popup::close_all(ctx),
            Layer::CallStage => self.video.leave_window(ctx),
            Layer::Details => self.info_drawer = false,
            Layer::Picker => self.conversation.composer_mut().close_picker(),
            Layer::SelectText => crate::msg_select::end_text(ctx),
            Layer::MultiSelect => crate::msg_select::cancel(ctx),
            Layer::ChatSearch => self.conversation.close_search(),
            Layer::ListSearch => self.chat_list.close_search(ctx),
            Layer::ListSelect => self.chat_list.end_selection(),
            Layer::Recording => self.conversation.composer_mut().ask_discard_recording(),
            Layer::Conversation => self.model.lock().state_mut().close_conversation(),
            Layer::Notifications => {
                self.noti_open = false;
                self.catch_up_open = false;
            }
            Layer::Section => self.section = Section::Messages,
            Layer::Gallery => {
                self.gallery.back();
            }
        }
        ctx.request_repaint();
        Back::Done
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use zalor_model::{
        ClientEvent, ConvId, Conversation, ConversationKind, GroupMembers, IncomingMessage,
        MessageBody, MsgId, Timestamp, UserId,
    };

    use super::super::tests::Rig;
    use super::*;

    pub(in crate::app) const CONV: &str = "g";

    /// The app on screen, signed in, with a group chat of one message.
    pub(in crate::app) struct Screen {
        pub rig: Rig,
        pub ctx: egui::Context,
        pub size: egui::Vec2,
        time: f64,
        output: egui::FullOutput,
    }

    impl Screen {
        pub(in crate::app) fn new(width: f32) -> Self {
            let rig = Rig::new();
            rig.signed_in();
            let conv = ConvId::new(CONV);
            rig.events
                .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                    conv.clone(),
                    ConversationKind::Group { member_count: 3 },
                    "Nhóm",
                )]));
            rig.events.send(ClientEvent::HistoryLoaded {
                conv: conv.clone(),
                messages: vec![IncomingMessage {
                    server_id: MsgId::new("m"),
                    local_id: None,
                    sender: UserId::new("lan"),
                    ts: Timestamp(1_700_000_000_000),
                    body: MessageBody::Text("hello".into()),
                    reactions: zalor_model::Reactions::default(),
                }],
                has_older: false,
            });
            rig.events.send(ClientEvent::GroupMembersLoaded {
                conv,
                members: GroupMembers {
                    members: vec![UserId::new("me"), UserId::new("lan")],
                    admins: vec![],
                    owner: Some(UserId::new("me")),
                },
                profiles: vec![],
            });
            rig.pump();
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            // As in the app: the keyboard's plugin also cuts the tree a screen reader gets.
            crate::focus_keys::install(&ctx);
            let mut screen = Self {
                rig,
                ctx,
                size: egui::vec2(width, 700.0),
                time: 0.0,
                output: egui::FullOutput::default(),
            };
            screen.settle();
            screen
        }

        pub(in crate::app) fn with_chat(width: f32) -> Self {
            let mut screen = Self::new(width);
            screen.open_chat();
            screen
        }

        pub(in crate::app) fn open_chat(&mut self) {
            let conv = ConvId::new(CONV);
            self.rig
                .app
                .model()
                .lock()
                .state_mut()
                .open_conversation(&conv);
            self.settle();
        }

        pub(in crate::app) fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_dropping(events, Vec::new());
        }

        /// A frame with files dropped on the window.
        pub(in crate::app) fn frame_dropping(
            &mut self,
            events: Vec<egui::Event>,
            dropped_files: Vec<egui::DroppedFileHandle>,
        ) {
            self.rig.pump();
            self.time += 0.05;
            let input = egui::RawInput {
                events,
                dropped_files,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time),
                ..Default::default()
            };
            let app = &mut self.rig.app;
            self.output = self.ctx.run_ui(input, |ui| app.draw(ui));
            self.output.textures_delta.clear();
        }

        pub(in crate::app) fn settle(&mut self) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
        }

        pub(in crate::app) fn click(&mut self, glyph: &str) {
            fn find(shape: &egui::Shape, glyph: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == glyph => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()).center())
                    }
                    egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, glyph)),
                    _ => None,
                }
            }
            let at = self
                .output
                .shapes
                .iter()
                .rev()
                .find_map(|s| find(&s.shape, glyph))
                .expect("the button is painted");
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(at), button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }

        pub(in crate::app) fn type_message(&mut self, text: &str) {
            crate::composer::request_prefill(&self.ctx, ConvId::new(CONV), String::new());
            self.settle();
            self.frame(vec![egui::Event::Text(text.to_owned())]);
            self.settle();
        }

        pub(in crate::app) fn message(&mut self) -> u64 {
            let model = self.rig.app.model().lock();
            let window = model.state().messages(&ConvId::new(CONV));
            window.and_then(|w| w.iter().next()).expect("a message").uid
        }

        pub(in crate::app) fn layers(&self) -> Vec<Layer> {
            self.rig.app.layers(&self.ctx)
        }

        pub(in crate::app) fn depth(&self) -> u32 {
            self.rig.app.back_depth(&self.ctx)
        }

        /// Back as `platform/android.rs` and `platform/web_back.rs` do it.
        pub(in crate::app) fn back(&mut self) -> Back {
            let back = self.rig.app.back(&self.ctx);
            if back == Back::Escape {
                self.frame([true, false].map(escape_key).to_vec());
            }
            self.settle();
            back
        }

        /// What the last frame told screen readers.
        pub(in crate::app) fn tree(&self) -> egui::accesskit::TreeUpdate {
            let update = self.output.platform_output.accesskit_update.clone();
            update.expect("accesskit is on")
        }

        /// Whether the last frame asked for a site to be opened.
        pub(in crate::app) fn opened_a_site(&self) -> bool {
            let commands = &self.output.platform_output.commands;
            commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::OpenUrl(_)))
        }

        /// What the last frame painted.
        pub(in crate::app) fn painted(&self) -> &[egui::epaint::ClippedShape] {
            &self.output.shapes
        }

        pub(in crate::app) fn chat_open(&self) -> bool {
            self.rig.app.model().lock().state().active().is_some()
        }
    }

    fn photo(screen: &mut Screen) {
        let item = crate::image_viewer::ViewerItem {
            url: "https://p.test/back.png".into(),
            name: "back.png".into(),
            thumb_url: String::new(),
            origin: None,
        };
        crate::image_viewer::open(&screen.ctx, vec![item], 0);
    }

    fn forward(screen: &mut Screen) {
        let uid = screen.message();
        screen
            .rig
            .app
            .conversation
            .open_forward(ConvId::new(CONV), uid);
    }

    fn select_text(screen: &mut Screen) {
        let uid = screen.message();
        crate::msg_select::begin_text(&screen.ctx, CONV, uid);
    }

    fn multi_select(screen: &mut Screen) {
        let uid = screen.message();
        crate::msg_select::begin(&screen.ctx, CONV, uid);
    }

    pub(in crate::app) fn record(screen: &mut Screen) {
        let composer = screen.rig.app.conversation.composer_mut();
        composer.record_for_test(&ConvId::new(CONV));
    }

    type Open = fn(&mut Screen);

    #[test]
    fn back_closes_each_layer_and_keeps_the_chat() {
        let table: [(&str, Layer, Open); 12] = [
            ("emoji panel", Layer::Menu, |s| {
                s.click(crate::icons::SMILEY);
            }),
            ("forward dialog", Layer::Dialog, forward),
            ("photo viewer", Layer::Viewer, photo),
            ("details", Layer::Details, |s| s.rig.app.info_drawer = true),
            ("mentions", Layer::Picker, |s| s.type_message("@")),
            ("quick messages", Layer::Picker, |s| s.type_message("/")),
            ("command", Layer::Picker, |s| s.type_message("@gif cat")),
            ("select text", Layer::SelectText, select_text),
            ("multi-select", Layer::MultiSelect, multi_select),
            ("search", Layer::ChatSearch, |s| {
                s.rig.app.conversation.toggle_search();
            }),
            ("more menu", Layer::Menu, |s| {
                s.click(crate::icons::DOTS_THREE);
            }),
            ("voice recording", Layer::Recording, record),
        ];
        for (name, layer, open) in table {
            let mut s = Screen::with_chat(1000.0);
            assert_eq!(s.layers(), [Layer::Conversation], "{name}");
            open(&mut s);
            s.settle();
            assert_eq!(s.layers(), [layer, Layer::Conversation], "{name}");
            assert_eq!(s.depth(), 2, "{name}");
            let back = s.back();
            assert_ne!(back, Back::Leave, "{name}");
            assert!(s.chat_open(), "{name}");
            if layer == Layer::Recording {
                // Back asks first; a second Back keeps the recording.
                assert_eq!(
                    s.layers(),
                    [Layer::Dialog, Layer::Recording, Layer::Conversation]
                );
                assert_eq!(s.depth(), 3);
                assert_eq!(s.back(), Back::Escape);
                assert_eq!(s.layers(), [Layer::Recording, Layer::Conversation]);
                continue;
            }
            assert_eq!(s.layers(), [Layer::Conversation], "{name}");
            assert_eq!(s.depth(), 1, "{name}");
            assert_eq!(s.back(), Back::Done, "{name}");
            assert!(!s.chat_open(), "{name}");
            assert_eq!(s.depth(), 0, "{name}");
            assert_eq!(s.back(), Back::Leave, "{name}");
        }
    }

    /// Stacked, each Back takes the top one only: the Escape a dialog or viewer gets does not
    /// also end the modes under it.
    #[test]
    fn back_closes_stacked_layers_one_at_a_time() {
        let mut s = Screen::with_chat(1000.0);
        record(&mut s);
        s.rig.app.conversation.toggle_search();
        multi_select(&mut s);
        s.settle();
        photo(&mut s);
        s.settle();
        let mut left = vec![
            Layer::Viewer,
            Layer::MultiSelect,
            Layer::ChatSearch,
            Layer::Recording,
            Layer::Conversation,
        ];
        while left.len() > 2 {
            assert_eq!(s.layers(), left);
            assert_eq!(s.depth() as usize, left.len());
            s.back();
            left.remove(0);
        }
        assert_eq!(s.layers(), left);
        forward(&mut s);
        s.settle();
        assert_eq!(s.back(), Back::Escape);
        assert_eq!(s.layers(), left, "the recording is still there");
    }

    #[test]
    fn back_goes_up_sections_and_the_notification_list() {
        for (width, section) in [(360.0, Section::Contacts), (1000.0, Section::Todo)] {
            let mut s = Screen::new(width);
            s.rig.app.section = section;
            s.settle();
            assert_eq!(s.layers(), [Layer::Section]);
            assert_eq!(s.back(), Back::Done);
            assert_eq!(s.rig.app.section, Section::Messages);
            assert_eq!((s.depth(), s.back()), (0, Back::Leave));
        }
    }

    /// On a phone the chat covers the list it was opened from: Back closes the chat first, not
    /// the hidden list.
    #[test]
    fn back_from_a_chat_returns_to_the_notification_list() {
        for width in [360.0, 1000.0] {
            let mut s = Screen::new(width);
            s.rig.app.noti_open = true;
            s.open_chat();
            assert_eq!(s.layers(), [Layer::Conversation, Layer::Notifications]);
            assert_eq!(s.back(), Back::Done);
            assert!(!s.chat_open() && s.rig.app.noti_open);
            assert_eq!(s.layers(), [Layer::Notifications]);
            assert_eq!(s.back(), Back::Done);
            assert!(!s.rig.app.noti_open);
            assert_eq!(s.depth(), 0);
        }
    }

    /// The page has one history entry a level. One dialog over another counts as one, so the
    /// page hears the depth again after each Back and keeps an entry for the second.
    #[test]
    fn the_page_hears_the_depth_again_after_each_back() {
        let mut s = Screen::new(1000.0);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&heard);
        let web = crate::web_back::WebBack::new(move |d| sink.borrow_mut().push(d));
        let mut driver = crate::web_back::Driver::new(web.clone(), &s.ctx);
        let mut pass = |s: &mut Screen| {
            for _ in 0..6 {
                let mut input = egui::RawInput::default();
                driver.before_pass(&mut s.rig.app, &s.ctx, &mut input);
                let events = std::mem::take(&mut input.events);
                s.frame(events);
            }
        };
        s.rig.app.section = Section::Contacts;
        settings_dialog(&mut s);
        pass(&mut s);
        let before = heard.borrow().clone();
        assert_eq!(before.last(), Some(&2));
        web.request();
        pass(&mut s);
        assert!(heard.borrow().len() > before.len());
        assert_eq!(heard.borrow().last(), Some(&1));
    }

    fn click_text_dialog(s: &mut Screen) {
        forward(s);
        s.settle();
    }

    /// Two dialogs are two levels, and each Back closes one.
    #[test]
    fn stacked_dialogs_are_a_level_each() {
        let mut s = Screen::with_chat(1000.0);
        settings_dialog(&mut s);
        click_text_dialog(&mut s);
        let two = [Layer::Dialog, Layer::Dialog, Layer::Conversation];
        assert_eq!(s.layers(), two);
        assert_eq!(s.depth(), 3);
        assert_eq!(s.back(), Back::Escape);
        assert_eq!(s.layers(), two[1..]);
        assert_eq!(s.back(), Back::Escape);
        assert_eq!(s.layers(), [Layer::Conversation]);
    }

    /// A call's stage takes the window: Back gives the window back and the call goes on.
    #[test]
    fn back_leaves_the_call_stage_without_hanging_up() {
        for width in [360.0, 1000.0] {
            let mut s = Screen::with_chat(width);
            s.rig.events.send(ClientEvent::CallStarted {
                call_id: 5,
                conv: ConvId::new(CONV),
                peer: UserId::new("lan"),
                video: true,
            });
            s.settle();
            let _ = s.rig.commands.try_iter().count();
            assert_eq!(s.layers(), [Layer::CallStage, Layer::Conversation]);
            assert_eq!(s.back(), Back::Done);
            assert_eq!(s.layers(), [Layer::Conversation], "{width}");
            assert!(s.rig.app.model().lock().state().call().is_some());
            let hung_up = s
                .rig
                .commands
                .try_iter()
                .any(|c| matches!(c, zalor_model::Command::Call(_)));
            assert!(!hung_up);
        }
    }

    fn select_in_list(s: &mut Screen) {
        s.rig.app.chat_list.start_selection(ConvId::new(CONV));
        s.settle();
    }

    fn search_the_list(s: &mut Screen) {
        s.rig.app.focus_search();
        s.settle();
        s.frame(vec![egui::Event::Text("Nh".to_owned())]);
        s.settle();
    }

    /// The list's search and selection are levels, also with a chat beside or over the list.
    #[test]
    fn back_ends_the_list_search_and_selection() {
        for width in [360.0, 1000.0] {
            let mut s = Screen::new(width);
            select_in_list(&mut s);
            search_the_list(&mut s);
            assert_eq!(s.layers(), [Layer::ListSearch, Layer::ListSelect]);
            assert_eq!(s.back(), Back::Done);
            assert_eq!(s.layers(), [Layer::ListSelect], "{width}");
            assert_eq!(s.back(), Back::Done);
            assert_eq!((s.depth(), s.back()), (0, Back::Leave));

            select_in_list(&mut s);
            s.open_chat();
            let order = if width < 600.0 {
                [Layer::Conversation, Layer::ListSelect]
            } else {
                [Layer::ListSelect, Layer::Conversation]
            };
            assert_eq!(s.layers(), order, "{width}");
            s.back();
            assert_eq!(s.layers(), order[1..]);
            if width >= 600.0 {
                // The drawer covers the list as well.
                select_in_list(&mut s);
                s.rig.app.info_drawer = true;
                s.settle();
                let under = [Layer::Details, Layer::ListSelect, Layer::Conversation];
                assert_eq!(s.layers(), under);
            }
        }
    }

    /// An incoming call's prompt ignores Escape. The page must not be given its entry back after
    /// each Back, or it could never be left.
    #[test]
    fn a_dialog_that_stays_does_not_hold_the_page() {
        let mut s = Screen::new(1000.0);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&heard);
        let web = crate::web_back::WebBack::new(move |d| sink.borrow_mut().push(d));
        let mut driver = crate::web_back::Driver::new(web.clone(), &s.ctx);
        let mut pass = |s: &mut Screen| {
            for _ in 0..8 {
                let mut input = egui::RawInput::default();
                driver.before_pass(&mut s.rig.app, &s.ctx, &mut input);
                let events = std::mem::take(&mut input.events);
                s.frame(events);
            }
        };
        s.rig.events.send(ClientEvent::CallIncoming {
            call_id: 9,
            conv: ConvId::new(CONV),
            peer: UserId::new("lan"),
            peer_name: "Lan".into(),
            video: false,
        });
        s.settle();
        pass(&mut s);
        assert_eq!(heard.borrow().last(), Some(&1));
        let told = heard.borrow().len();
        web.request();
        pass(&mut s);
        assert_eq!(s.layers(), [Layer::Dialog], "the prompt stays");
        assert_eq!(heard.borrow().len(), told, "no new entry");
    }

    /// The settings dialog, as the rail opens it.
    fn settings_dialog(s: &mut Screen) {
        s.rig.app.dialog = Some(crate::dialogs::Dialog::Settings(
            crate::dialogs::Page::default(),
        ));
        s.settle();
    }
}
