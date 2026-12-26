//! The keyboard shortcut registry.
//!
//! Every shortcut zalor reacts to is listed once in [`BINDINGS`], with the part of the window it
//! works in ([`Scope`]). The help dialog (Ctrl+/) prints this list, the window asks [`poll`] for
//! the global ones, and a test ([`conflicts`]) fails when two bindings that can be active at the
//! same time share a key. The composer's bold, italic and undo keys are listed here for the help
//! dialog and for that test, but the composer handles them itself, because they depend on the
//! text field's focus; Ctrl+B is bold there, so the sidebar toggle is Ctrl+Shift+B. The in-chat
//! search box's Enter / Shift+Enter are listed the same way. The official client has no key for
//! the in-chat search (only the header button), so neither has zalor; Ctrl+F is the global
//! search ([`crate::UiApp::focus_search`]).
//!
//! The official client's list (Zalo PC "Hotkeys") is mostly composer keys and the screenshot
//! chord; the global ones (search, new group, switching conversations) follow the same
//! conventions as other chat clients.

use egui::{Context, Key, KeyboardShortcut, Modifiers};

use crate::i18n::t;
use crate::layout::SIDEBAR_SHORTCUT;

/// Where a shortcut works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere in the main window.
    Global,
    /// While the message box has the keyboard focus.
    Composer,
    /// While a picture is open full screen.
    Viewer,
    /// While the in-chat search box (the conversation header's search button) has the focus.
    InChatSearch,
}

impl Scope {
    /// Two scopes can be active in the same moment (and so must not share keys).
    fn overlaps(self, other: Self) -> bool {
        self == other || self == Self::Global || other == Self::Global
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Global => "shortcuts.scope_global",
            Self::Composer => "shortcuts.scope_composer",
            Self::Viewer => "shortcuts.scope_viewer",
            Self::InChatSearch => "shortcuts.scope_in_chat_search",
        }
    }
}

/// Something a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// The command palette (`search/palette.rs`).
    CommandPalette,
    /// The open conversation in a window of its own.
    OpenWindow,
    FocusSearch,
    /// The "Catch up" page.
    CatchUp,
    /// Only the unread chats, or all again.
    FilterUnread,
    /// The chat list's filter menu.
    OpenFilters,
    NewGroup,
    NextConversation,
    PreviousConversation,
    /// Conversation `n` (1 to 9) of the chat list.
    GoTo(u8),
    ToggleSidebar,
    OpenSettings,
    ShowShortcuts,
    /// Lock the window with the app-lock passcode (without one: set it).
    LockApp,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CloseDialog,
    /// The menu of what has the keyboard (`style/keyboard.rs`; the Menu key too).
    ContextMenu,
    Bold,
    Italic,
    Underline,
    Undo,
    Redo,
    Send,
    NewLine,
    Screenshot,
    ScreenshotHidden,
    ViewerNext,
    ViewerPrevious,
    /// The in-chat search's older / newer match.
    SearchOlder,
    SearchNewer,
    /// The next or previous message result of the search of everything.
    NextResult,
    PreviousResult,
}

impl Action {
    /// The language key of what it does.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::CommandPalette => "shortcuts.palette",
            Self::OpenWindow => "shortcuts.open_window",
            Self::FocusSearch => "shortcuts.search",
            Self::CatchUp => "shortcuts.catch_up",
            Self::FilterUnread => "shortcuts.filter_unread",
            Self::OpenFilters => "shortcuts.filters",
            Self::NewGroup => "shortcuts.new_group",
            Self::NextConversation => "shortcuts.next_chat",
            Self::PreviousConversation => "shortcuts.previous_chat",
            Self::GoTo(_) => "shortcuts.go_to",
            Self::ToggleSidebar => "shortcuts.sidebar",
            Self::OpenSettings => "shortcuts.settings",
            Self::ShowShortcuts => "shortcuts.help",
            Self::LockApp => "shortcuts.lock",
            Self::ZoomIn => "shortcuts.zoom_in",
            Self::ZoomOut => "shortcuts.zoom_out",
            Self::ZoomReset => "shortcuts.zoom_reset",
            Self::CloseDialog => "shortcuts.close",
            Self::ContextMenu => "shortcuts.context_menu",
            Self::Bold => "shortcuts.bold",
            Self::Italic => "shortcuts.italic",
            Self::Underline => "shortcuts.underline",
            Self::Undo => "shortcuts.undo",
            Self::Redo => "shortcuts.redo",
            Self::Send => "shortcuts.send",
            Self::NewLine => "shortcuts.newline",
            Self::Screenshot => "shortcuts.screenshot",
            Self::ScreenshotHidden => "shortcuts.screenshot_hidden",
            Self::ViewerNext => "shortcuts.viewer_next",
            Self::ViewerPrevious => "shortcuts.viewer_previous",
            Self::SearchOlder => "shortcuts.search_older",
            Self::SearchNewer => "shortcuts.search_newer",
            Self::NextResult => "find.next_result",
            Self::PreviousResult => "find.previous_result",
        }
    }

    /// Handled somewhere else than [`poll`] (its own code consumes the key).
    fn external(self) -> bool {
        matches!(
            self,
            Self::ZoomIn
                | Self::ZoomOut
                | Self::ZoomReset
                | Self::CloseDialog
                | Self::ContextMenu
                | Self::Bold
                | Self::Italic
                | Self::Underline
                | Self::Undo
                | Self::Redo
                | Self::Send
                | Self::NewLine
                | Self::Screenshot
                | Self::ScreenshotHidden
                | Self::ViewerNext
                | Self::ViewerPrevious
                | Self::SearchOlder
                | Self::SearchNewer
        )
    }
}

/// One key for one action.
#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub action: Action,
    pub shortcut: KeyboardShortcut,
    pub scope: Scope,
}

const fn bind(action: Action, modifiers: Modifiers, key: Key, scope: Scope) -> Binding {
    Binding {
        action,
        shortcut: KeyboardShortcut::new(modifiers, key),
        scope,
    }
}

const CMD: Modifiers = Modifiers::COMMAND;
const CMD_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const CMD_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);
const NONE: Modifiers = Modifiers::NONE;

/// Every shortcut, in the order the help dialog lists them.
pub const BINDINGS: &[Binding] = &[
    bind(Action::CommandPalette, CMD, Key::K, Scope::Global),
    bind(Action::FocusSearch, CMD, Key::F, Scope::Global),
    bind(Action::NextResult, NONE, Key::F3, Scope::Global),
    bind(
        Action::PreviousResult,
        Modifiers::SHIFT,
        Key::F3,
        Scope::Global,
    ),
    bind(Action::NewGroup, CMD, Key::N, Scope::Global),
    bind(Action::CatchUp, CMD_SHIFT, Key::A, Scope::Global),
    // Not Ctrl+Shift+U: IBus takes that for typing a character by its number.
    bind(Action::FilterUnread, CMD_SHIFT, Key::M, Scope::Global),
    bind(Action::OpenFilters, CMD_SHIFT, Key::L, Scope::Global),
    bind(Action::OpenWindow, CMD_SHIFT, Key::O, Scope::Global),
    bind(Action::NextConversation, CMD, Key::Tab, Scope::Global),
    bind(Action::NextConversation, CMD, Key::PageDown, Scope::Global),
    bind(
        Action::PreviousConversation,
        CMD_SHIFT,
        Key::Tab,
        Scope::Global,
    ),
    bind(
        Action::PreviousConversation,
        CMD,
        Key::PageUp,
        Scope::Global,
    ),
    bind(Action::GoTo(1), CMD, Key::Num1, Scope::Global),
    bind(Action::GoTo(2), CMD, Key::Num2, Scope::Global),
    bind(Action::GoTo(3), CMD, Key::Num3, Scope::Global),
    bind(Action::GoTo(4), CMD, Key::Num4, Scope::Global),
    bind(Action::GoTo(5), CMD, Key::Num5, Scope::Global),
    bind(Action::GoTo(6), CMD, Key::Num6, Scope::Global),
    bind(Action::GoTo(7), CMD, Key::Num7, Scope::Global),
    bind(Action::GoTo(8), CMD, Key::Num8, Scope::Global),
    bind(Action::GoTo(9), CMD, Key::Num9, Scope::Global),
    Binding {
        action: Action::ToggleSidebar,
        shortcut: SIDEBAR_SHORTCUT,
        scope: Scope::Global,
    },
    bind(Action::OpenSettings, CMD, Key::Comma, Scope::Global),
    bind(Action::ShowShortcuts, CMD, Key::Slash, Scope::Global),
    bind(Action::LockApp, CMD, Key::L, Scope::Global),
    bind(Action::ZoomIn, CMD, Key::Plus, Scope::Global),
    bind(Action::ZoomIn, CMD, Key::Equals, Scope::Global),
    bind(Action::ZoomOut, CMD, Key::Minus, Scope::Global),
    bind(Action::ZoomReset, CMD, Key::Num0, Scope::Global),
    bind(Action::CloseDialog, NONE, Key::Escape, Scope::Global),
    bind(
        Action::ContextMenu,
        Modifiers::SHIFT,
        Key::F10,
        Scope::Global,
    ),
    bind(Action::Bold, CMD, Key::B, Scope::Composer),
    bind(Action::Italic, CMD, Key::I, Scope::Composer),
    bind(Action::Underline, CMD, Key::U, Scope::Composer),
    bind(Action::Undo, CMD, Key::Z, Scope::Composer),
    bind(Action::Redo, CMD_SHIFT, Key::Z, Scope::Composer),
    bind(Action::Redo, CMD, Key::Y, Scope::Composer),
    bind(Action::Send, NONE, Key::Enter, Scope::Composer),
    bind(
        Action::NewLine,
        Modifiers::SHIFT,
        Key::Enter,
        Scope::Composer,
    ),
    bind(Action::Screenshot, CMD_ALT, Key::S, Scope::Global),
    bind(Action::ScreenshotHidden, CMD_ALT, Key::A, Scope::Global),
    bind(Action::ViewerNext, NONE, Key::ArrowRight, Scope::Viewer),
    bind(Action::ViewerPrevious, NONE, Key::ArrowLeft, Scope::Viewer),
    bind(Action::SearchOlder, NONE, Key::Enter, Scope::InChatSearch),
    bind(
        Action::SearchNewer,
        Modifiers::SHIFT,
        Key::Enter,
        Scope::InChatSearch,
    ),
];

/// Pairs of bindings for different actions that share a key while both can be active. The list
/// is empty unless two entries of [`BINDINGS`] clash.
pub fn conflicts() -> Vec<(Action, Action)> {
    let mut found = Vec::new();
    for (i, a) in BINDINGS.iter().enumerate() {
        for b in &BINDINGS[i + 1..] {
            if a.shortcut == b.shortcut && a.action != b.action && a.scope.overlaps(b.scope) {
                found.push((a.action, b.action));
            }
        }
    }
    found
}

/// `shortcut` for this platform: "Ctrl+F", "⌘F" on macOS. Punctuation keys are written as the
/// character, not egui's key name ("Ctrl+," not "Ctrl+Comma").
pub fn format(ctx: &Context, shortcut: &KeyboardShortcut) -> String {
    let key = match shortcut.logical_key {
        Key::Comma => ",",
        Key::Slash => "/",
        Key::Plus => "+",
        Key::Equals => "=",
        Key::Minus => "-",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Escape => "Esc",
        Key::PageDown => "PgDn",
        Key::PageUp => "PgUp",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        other => return ctx.format_shortcut(&KeyboardShortcut::new(shortcut.modifiers, other)),
    };
    // egui knows the platform's modifier names; borrow them by formatting a letter key.
    let with_letter = ctx.format_shortcut(&KeyboardShortcut::new(shortcut.modifiers, Key::A));
    match with_letter.strip_suffix('A') {
        Some(modifiers) => format!("{modifiers}{key}"),
        None => key.to_owned(),
    }
}

/// Whether `action` exists where zalor runs: Android has windows of the app's own on large
/// screens only, and takes its own screenshots.
pub fn offered(action: Action, android: bool) -> bool {
    !android
        || match action {
            Action::OpenWindow => crate::host::windows::offered(),
            Action::Screenshot | Action::ScreenshotHidden => false,
            _ => true,
        }
}

/// The lines of a list of shortcuts for `scope`: the first binding of each action, and Ctrl+1 to
/// Ctrl+9 as one.
pub fn listed(bindings: &[Binding], scope: Scope, android: bool) -> Vec<Binding> {
    let mut out: Vec<Binding> = Vec::new();
    for b in bindings.iter().filter(|b| b.scope == scope) {
        if offered(b.action, android)
            && !matches!(b.action, Action::GoTo(2..))
            && !out.iter().any(|o| o.action == b.action)
        {
            out.push(*b);
        }
    }
    out
}

/// The keys of `action`, formatted for this platform.
pub fn keys_text(ctx: &Context, action: Action) -> String {
    let shots = crate::screenshot_keys::current(ctx);
    match action {
        Action::Screenshot => return format(ctx, &shots.capture.shortcut()),
        Action::ScreenshotHidden => return format(ctx, &shots.hidden.shortcut()),
        _ => {}
    }
    crate::keymap::live(ctx)
        .iter()
        .filter(|b| b.action == action)
        .map(|b| format(ctx, &b.shortcut))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn held() -> egui::Id {
    egui::Id::unique("zalor-shortcuts-held")
}

/// Leaves the keys alone on the next pass: a new shortcut is being typed.
pub fn hold(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(held(), pass + 1));
}

/// Consumes the global shortcuts pressed this frame and returns what they ask for. Actions whose
/// keys other code consumes (zoom, sidebar, Escape, the composer's) are not returned.
pub fn poll(ctx: &Context) -> Vec<Action> {
    if ctx
        .data(|d| d.get_temp::<u64>(held()))
        .is_some_and(|p| p >= ctx.cumulative_pass_nr())
    {
        return Vec::new();
    }
    // egui matches a shortcut even when the press holds extra Shift or Alt, and consumes it. The
    // keys with more modifiers go first, so Ctrl+Shift+Tab is not taken as Ctrl+Tab.
    let mut live: Vec<Binding> = crate::keymap::live(ctx)
        .into_iter()
        .filter(|b| b.scope == Scope::Global && !b.action.external())
        .collect();
    live.sort_by_key(|b| {
        let m = b.shortcut.modifiers;
        std::cmp::Reverse(u8::from(m.shift) + u8::from(m.alt))
    });
    ctx.input_mut(|i| {
        live.into_iter()
            .filter(|b| i.consume_shortcut(&b.shortcut))
            .map(|b| b.action)
            .collect()
    })
}

/// The label of `action`, with the number for [`Action::GoTo`] left to the caller.
pub fn label(action: Action) -> &'static str {
    t(action.label_key())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responsive_tests::{SYSTEMS, command};

    #[test]
    fn no_two_shortcuts_clash() {
        assert_eq!(conflicts(), Vec::new());
    }

    #[test]
    fn the_checker_finds_a_clash() {
        // The same key in the composer and globally would be reported; check the overlap rule.
        assert!(Scope::Global.overlaps(Scope::Composer));
        assert!(Scope::Composer.overlaps(Scope::Composer));
        assert!(!Scope::Composer.overlaps(Scope::Viewer));
        assert!(!Scope::Composer.overlaps(Scope::InChatSearch));
        assert!(Scope::InChatSearch.overlaps(Scope::Global));
    }

    /// The keys every part of the window added are in the registry and do not clash: Ctrl+F is
    /// the global search, Ctrl+Shift+B the sidebar, Ctrl+B bold, and zoom keeps Ctrl +/-/0.
    #[test]
    fn the_merged_bindings_are_registered() {
        let find = |action| {
            BINDINGS
                .iter()
                .filter(|b| b.action == action)
                .map(|b| (b.shortcut, b.scope))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            find(Action::FocusSearch),
            [(KeyboardShortcut::new(CMD, Key::F), Scope::Global)]
        );
        assert_eq!(
            find(Action::ToggleSidebar),
            [(KeyboardShortcut::new(CMD_SHIFT, Key::B), Scope::Global)]
        );
        assert_eq!(
            find(Action::Bold),
            [(KeyboardShortcut::new(CMD, Key::B), Scope::Composer)]
        );
        assert_eq!(find(Action::ZoomIn).len(), 2);
        assert_eq!(
            find(Action::ZoomReset),
            [(KeyboardShortcut::new(CMD, Key::Num0), Scope::Global)]
        );
        assert_eq!(
            find(Action::SearchNewer),
            [(
                KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter),
                Scope::InChatSearch
            )]
        );
        // No global key opens the in-chat search.
        assert!(BINDINGS.iter().all(|b| b.scope != Scope::Global
            || b.shortcut.logical_key != Key::F
            || b.action == Action::FocusSearch));
        assert_eq!(conflicts(), Vec::new());
    }

    #[test]
    fn keys_are_written_for_people() {
        let ctx = Context::default();
        ctx.set_os(egui::os::OperatingSystem::Nix);
        let text = |action| keys_text(&ctx, action);
        assert_eq!(text(Action::FocusSearch), "Ctrl+F");
        assert_eq!(text(Action::OpenSettings), "Ctrl+,");
        assert_eq!(text(Action::ShowShortcuts), "Ctrl+/");
        assert_eq!(text(Action::ZoomIn), "Ctrl++ / Ctrl+=");
        assert_eq!(text(Action::GoTo(9)), "Ctrl+9");
        assert_eq!(text(Action::ToggleSidebar), "Ctrl+Shift+B");
        assert_eq!(text(Action::CloseDialog), "Esc");
        assert_eq!(text(Action::NewLine), "Shift+Enter");
        assert_eq!(
            text(Action::PreviousConversation),
            "Ctrl+Shift+Tab / Ctrl+PgUp"
        );

        // macOS names the command key. The formatting looks at the fonts, which exist from the
        // first frame on.
        ctx.set_os(egui::os::OperatingSystem::Mac);
        crate::fonts::install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        assert_eq!(text(Action::FocusSearch), "Cmd+F");
        assert_eq!(text(Action::ToggleSidebar), "Shift+Cmd+B");
    }

    #[test]
    fn bold_stays_on_ctrl_b() {
        let bold = BINDINGS
            .iter()
            .find(|b| b.action == Action::Bold)
            .expect("bold is listed");
        assert_eq!(bold.shortcut, KeyboardShortcut::new(CMD, Key::B));
        assert_eq!(bold.scope, Scope::Composer);
        let sidebar = BINDINGS
            .iter()
            .find(|b| b.action == Action::ToggleSidebar)
            .expect("the sidebar toggle is listed");
        assert_ne!(sidebar.shortcut, bold.shortcut);
        assert!(sidebar.shortcut.modifiers.shift);
    }

    #[test]
    fn every_action_has_a_label_in_both_languages() {
        use crate::i18n::{Lang, with_lang};
        for b in BINDINGS {
            for lang in Lang::ALL {
                with_lang(lang, || {
                    let key = b.action.label_key();
                    assert_ne!(t(key), key, "{key} is missing in {lang:?}");
                });
            }
        }
    }

    fn polled(os: egui::os::OperatingSystem, keys: &[(Key, Modifiers)]) -> Vec<Action> {
        let ctx = Context::default();
        ctx.set_os(os);
        let events = keys
            .iter()
            .map(|&(key, modifiers)| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            })
            .collect();
        let mut got = Vec::new();
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| got = poll(ui.ctx()),
        )
        .textures_delta
        .clear();
        got
    }

    #[test]
    fn poll_consumes_global_shortcuts() {
        for os in SYSTEMS {
            let got = polled(
                os,
                &[
                    (Key::F, command(os)),
                    (Key::Num3, command(os)),
                    // Not ours: the composer's bold, and a plain letter.
                    (Key::B, command(os)),
                    (Key::A, Modifiers::NONE),
                ],
            );
            assert_eq!(got, [Action::FocusSearch, Action::GoTo(3)], "{os:?}");
        }
    }

    /// Control+Tab steps through the chats everywhere; Command+Tab is the Mac's own.
    #[test]
    fn ctrl_tab_and_ctrl_shift_tab_are_told_apart() {
        for os in SYSTEMS {
            let ctrl = Modifiers {
                ctrl: true,
                command: !os.is_mac(),
                ..Modifiers::NONE
            };
            let mut got = polled(
                os,
                &[(Key::Tab, ctrl), (Key::Tab, ctrl.plus(Modifiers::SHIFT))],
            );
            got.sort_by_key(|a| format!("{a:?}"));
            assert_eq!(
                got,
                [Action::NextConversation, Action::PreviousConversation],
                "{os:?}"
            );
        }
        let mac = egui::os::OperatingSystem::Mac;
        assert_eq!(polled(mac, &[(Key::Tab, command(mac))]), []);
    }

    /// The filters' keys, also next to Ctrl+L (lock) and in the list of the palette.
    #[test]
    fn the_filter_keys_are_told_apart_from_the_lock() {
        for os in SYSTEMS {
            let shift = command(os).plus(Modifiers::SHIFT);
            assert_eq!(
                polled(os, &[(Key::L, shift)]),
                [Action::OpenFilters],
                "{os:?}"
            );
            assert_eq!(
                polled(os, &[(Key::M, shift)]),
                [Action::FilterUnread],
                "{os:?}"
            );
            assert_eq!(polled(os, &[(Key::L, command(os))]), [Action::LockApp]);
        }
    }
}
