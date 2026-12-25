//! What goes between the page (apps/zalor-web) and the app on the web, apart from Back: the colour
//! emoji font, the system's preferences, pictures pasted, dropped or opened, shared text, the
//! accessibility tree, the unread badge and the sign-out.
//!
//! Everything runs on the browser's one thread. The page calls [`send`]; the app tells the page
//! through the function given to [`on_page`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;

use egui::{Context, FullOutput, RawInput};

use zalor_model::ConvId;

use super::{Incoming, Share, decode_pasted, deliver, shared_text, web_a11y};
use crate::{Lang, SystemAppearance};

/// The most pictures that wait for the message box.
const MAX_HELD: usize = 10;

/// From the page.
pub enum FromPage {
    /// The downloaded `Noto-COLRv1.ttf.br`.
    EmojiFont(Vec<u8>),
    /// `prefers-contrast`, forced colours and `prefers-reduced-motion`.
    Appearance(SystemAppearance),
    /// `navigator.language`.
    Language(String),
    /// A pasted, dropped or opened picture, still encoded. It waits for the message box, where
    /// it becomes a chip that the user sends or removes.
    Picture(Vec<u8>),
    /// Text shared to the installed app.
    Share(String),
    /// A screen reader's request on a mirrored node.
    Action {
        node: String,
        action: String,
        value: Option<String>,
    },
}

/// To the page.
#[derive(Clone, Copy)]
pub enum ToPage<'a> {
    /// The accessibility tree as JSON, when it changed.
    Tree(&'a str),
    /// Unread messages, when the number changed.
    Badge(u32),
    /// How many pictures wait for a message box, or were refused (`held` 0, `refused` true).
    Pictures { held: usize, refused: bool },
    /// The account left: the page empties what it keeps.
    SignedOut,
}

type PageFn = Box<dyn Fn(ToPage<'_>)>;

#[derive(Default)]
struct Bridge {
    inbox: VecDeque<FromPage>,
    /// Pictures not yet in a box, each with the chat that was open when it came: the box that
    /// takes one of another chat says so.
    held: Vec<(Option<ConvId>, Arc<egui::ColorImage>)>,
    /// The open chat, and whether its message box is on screen.
    chat: Option<ConvId>,
    shown: bool,
    /// The open chat's box takes a picture now.
    takes: bool,
    ctx: Option<Context>,
}

thread_local! {
    static BRIDGE: RefCell<Bridge> = RefCell::default();
    static PAGE: RefCell<Option<PageFn>> = const { RefCell::new(None) };
    static APPEARANCE: Cell<Option<SystemAppearance>> = const { Cell::new(None) };
    static BADGE: Cell<u32> = const { Cell::new(0) };
    static SIGNED_IN: Cell<bool> = const { Cell::new(false) };
}

/// Sets who hears the app. Call before the UI starts.
pub fn on_page(page: impl Fn(ToPage<'_>) + 'static) {
    PAGE.with(|p| *p.borrow_mut() = Some(Box::new(page)));
}

fn tell(message: ToPage<'_>) {
    PAGE.with(|p| {
        if let Some(page) = &*p.borrow() {
            page(message);
        }
    });
}

/// Takes `message` for the next frame.
pub fn send(message: FromPage) {
    let ctx = BRIDGE.with(|b| {
        let mut b = b.borrow_mut();
        b.inbox.push_back(message);
        b.ctx.clone()
    });
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

pub(crate) fn system_appearance() -> Option<SystemAppearance> {
    APPEARANCE.get()
}

/// Once, when the app is made.
pub(crate) fn setup(ctx: &Context) {
    // The browser's own zoom does Ctrl +/-; egui's on top of it would zoom twice.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.enable_accesskit();
    ctx.add_plugin(TreePlugin::default());
    BRIDGE.with(|b| b.borrow_mut().ctx = Some(ctx.clone()));
}

/// Hands each pass's accessibility tree to the page.
#[derive(Default)]
struct TreePlugin {
    last: String,
}

impl egui::Plugin for TreePlugin {
    fn debug_name(&self) -> &'static str {
        "zalor web accessibility"
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        let Some(update) = &output.platform_output.accesskit_update else {
            return;
        };
        let lang = match crate::i18n::language() {
            Lang::Vi => "vi",
            Lang::En => "en",
        };
        let tree = web_a11y::tree_json(update, ctx.pixels_per_point() / native_scale(ctx), lang);
        if tree != self.last {
            tell(ToPage::Tree(&tree));
            self.last = tree;
        }
    }
}

/// The screen's pixels per CSS pixel.
fn native_scale(ctx: &Context) -> f32 {
    ctx.input(|i| i.viewport().native_pixels_per_point)
        .unwrap_or(1.0)
        .max(0.1)
}

/// Before each pass: what the page sent since the last one.
pub(crate) fn before_pass(ctx: &Context, raw: &mut RawInput) {
    // eframe hands a dropped file over by its name only; the page reads the files itself.
    raw.dropped_files.clear();
    let inbox = BRIDGE.with(|b| std::mem::take(&mut b.borrow_mut().inbox));
    let mut pictures = None;
    for message in inbox {
        match message {
            FromPage::EmojiFont(packed) => {
                if crate::fonts::set_noto_color_emoji(&packed) {
                    crate::fonts::install(ctx);
                } else {
                    log::warn!("the emoji font is not the one this build expects");
                }
            }
            FromPage::Appearance(appearance) => APPEARANCE.set(Some(appearance)),
            FromPage::Language(code) => {
                if let Some(lang) = Lang::from_code(&code) {
                    crate::i18n::set_system_language(lang);
                } else {
                    crate::i18n::set_system_language(Lang::En);
                }
            }
            FromPage::Picture(bytes) => {
                let room = BRIDGE.with(|b| b.borrow().held.len() < MAX_HELD);
                if let Some(image) = decode_pasted(&bytes).filter(|_| room) {
                    BRIDGE.with(|b| {
                        let b = &mut *b.borrow_mut();
                        b.held.push((b.chat.clone(), Arc::new(image)));
                    });
                    pictures.get_or_insert(false);
                } else {
                    pictures = Some(true);
                }
            }
            FromPage::Share(text) => {
                if let Some(text) = shared_text(&text) {
                    deliver(Incoming::Share(Share {
                        text: Some(text),
                        ..Share::default()
                    }));
                }
            }
            FromPage::Action {
                node,
                action,
                value,
            } => raw
                .events
                .extend(web_a11y::action(&node, &action, value.as_deref())),
        }
    }
    // A picture goes into the box on screen. The page asks for a chat to be opened meanwhile.
    let held = if crate::attach::input_reaches_chat(ctx) {
        BRIDGE.with(|b| {
            let b = &mut *b.borrow_mut();
            if !b.shown {
                return Vec::new();
            }
            // One of another chat waits on for a box that takes it; this chat's own goes in
            // and is answered there.
            let (takes, chat) = (b.takes, b.chat.clone());
            let (held, waits) = std::mem::take(&mut b.held)
                .into_iter()
                .partition(|(of, _)| takes || *of == chat);
            b.held = waits;
            held
        })
    } else {
        Vec::new()
    };
    if !held.is_empty() {
        // The box says where they are from, if that is another chat than its own.
        let chat = BRIDGE.with(|b| b.borrow().chat.clone());
        if let Some(from) = held
            .iter()
            .find_map(|(of, _)| of.clone().filter(|of| Some(of) != chat.as_ref()))
        {
            ctx.data_mut(|d| d.insert_temp(crate::front::pasted_from(), from));
        }
        raw.events
            .extend(held.into_iter().map(|(_, p)| egui::Event::PasteImage(p)));
        pictures.get_or_insert(false);
    }
    if let Some(refused) = pictures {
        let held = BRIDGE.with(|b| b.borrow().held.len());
        tell(ToPage::Pictures { held, refused });
    }
}

/// After the model took its events: the open chat, the badge, and the sign-out.
pub(crate) fn follow(signed_in: bool, unread: u32, chat: Option<ConvId>, shown: bool, takes: bool) {
    BRIDGE.with(|b| {
        let b = &mut *b.borrow_mut();
        (b.chat, b.shown, b.takes) = (chat, shown, takes);
    });
    if SIGNED_IN.replace(signed_in) && !signed_in {
        BRIDGE.with(|b| {
            let mut b = b.borrow_mut();
            b.held.clear();
            b.inbox
                .retain(|m| !matches!(m, FromPage::Picture(_) | FromPage::Share(_)));
        });
        tell(ToPage::SignedOut);
    }
    let unread = if signed_in { unread } else { 0 };
    if BADGE.replace(unread) != unread {
        tell(ToPage::Badge(unread));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// What the page was told, in words.
    fn record() -> Rc<RefCell<Vec<String>>> {
        let said = Rc::new(RefCell::new(Vec::new()));
        let into = said.clone();
        on_page(move |m| {
            into.borrow_mut().push(match m {
                ToPage::Tree(_) => "tree".to_owned(),
                ToPage::Badge(n) => format!("badge {n}"),
                ToPage::Pictures { held, refused } => format!("pictures {held} {refused}"),
                ToPage::SignedOut => "signed out".to_owned(),
            });
        });
        said
    }

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn pasted(raw: &RawInput) -> usize {
        raw.events
            .iter()
            .filter(|e| matches!(e, egui::Event::PasteImage(_)))
            .count()
    }

    fn open(chat: &str, shown: bool) {
        follow(false, 0, Some(ConvId::new(chat)), shown, true);
    }

    #[test]
    fn a_picture_waits_for_the_message_box() {
        let said = record();
        let ctx = Context::default();
        send(FromPage::Picture(png()));
        send(FromPage::Picture(b"not a picture".to_vec()));
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 0);
        assert_eq!(*said.borrow(), ["pictures 1 true"]);
        open("a", true);
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 1);
    }

    #[test]
    fn a_picture_waits_for_any_chat_and_says_where_it_is_from() {
        let _said = record();
        let ctx = Context::default();
        open("a", false);
        send(FromPage::Picture(png()));
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 0);
        open("b", true);
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 1);
        let from = ctx.data(|d| d.get_temp::<ConvId>(crate::front::pasted_from()));
        assert_eq!(from, Some(ConvId::new("a")));
    }

    #[test]
    fn a_picture_of_another_chat_waits_for_a_box_that_takes_it() {
        let _said = record();
        let ctx = Context::default();
        open("a", false);
        send(FromPage::Picture(png()));
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        follow(false, 0, Some(ConvId::new("locked")), true, false);
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 0);
        open("b", true);
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 1);
    }

    #[test]
    fn signing_out_drops_what_waited_and_clears_the_badge() {
        let said = record();
        let ctx = Context::default();
        follow(true, 3, None, false, true);
        follow(true, 3, None, false, true);
        send(FromPage::Picture(png()));
        before_pass(&ctx, &mut RawInput::default());
        send(FromPage::Share("for the old account".into()));
        follow(false, 3, None, false, true);
        assert_eq!(
            *said.borrow(),
            ["badge 3", "pictures 1 false", "signed out", "badge 0"]
        );
        open("a", true);
        let mut raw = RawInput::default();
        before_pass(&ctx, &mut raw);
        assert_eq!(pasted(&raw), 0);
        BRIDGE.with(|b| assert!(b.borrow().inbox.is_empty()));
    }
}
