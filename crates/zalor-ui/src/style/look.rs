//! How zalor is drawn. [`Look`] is the one value that decides it: light or dark, accent, high
//! contrast, motion and text size. It is kept on the context and read back with [`of`].
//! [`LookPrefs`] is what the user chose for the chats and is saved.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Context, Id, Vec2, vec2};
use serde::{Deserialize, Serialize};

use crate::contrast;
use crate::theme::{self, Palette};

/// How much air message bubbles have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    /// As Zalo web: bubbles hug their text and one sender's messages sit close together.
    #[default]
    Compact,
    /// The desktop client's roomier bubbles.
    Comfortable,
}

impl Density {
    /// Inside a framed bubble, its 1 px border included.
    pub(crate) fn pad(self) -> Vec2 {
        match self {
            Self::Compact => vec2(12.0, 8.0),
            Self::Comfortable => vec2(13.0, 13.0),
        }
    }
}

/// The accent colour of buttons, links and own bubbles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Blue,
    Teal,
    Green,
    Purple,
    Rose,
    Orange,
}

impl Accent {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Purple,
        Self::Rose,
        Self::Orange,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Blue => "look.accent_blue",
            Self::Teal => "look.accent_teal",
            Self::Green => "look.accent_green",
            Self::Purple => "look.accent_purple",
            Self::Rose => "look.accent_rose",
            Self::Orange => "look.accent_orange",
        }
    }
}

/// How dim a picture may be, in percent of the chat colour laid over it.
pub const MAX_DIM: u8 = 90;
pub const DEFAULT_DIM: u8 = 40;

/// What is behind the messages. The colours are zalor's own, drawn in code.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    /// The theme's chat colour (and the avatar picture, where that is on).
    #[default]
    Default,
    /// An index into `chat_bg::COLOURS`.
    Colour(u8),
    /// An index into `chat_bg::GRADIENTS`.
    Gradient(u8),
    /// An index into `chat_bg::PATTERNS`.
    Pattern(u8),
    /// A picture of the user's own, read from where it is.
    Picture { path: String, dim: u8 },
}

/// The path names the user's files: never printed.
impl std::fmt::Debug for Backdrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Default => f.write_str("Default"),
            Self::Colour(i) => write!(f, "Colour({i})"),
            Self::Gradient(i) => write!(f, "Gradient({i})"),
            Self::Pattern(i) => write!(f, "Pattern({i})"),
            Self::Picture { dim, .. } => write!(f, "Picture(dim {dim})"),
        }
    }
}

/// The look of every chat, as chosen (`settings.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookPrefs {
    pub accent: Accent,
    pub density: Density,
    pub backdrop: Backdrop,
}

/// The chats with a backdrop of their own, by conversation id.
pub type ChatBackdrops = BTreeMap<String, Backdrop>;

/// What decides how everything is drawn, worked out from the choices and handed down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub dark: bool,
    pub accent: Accent,
    /// Wins over the accent and over what is behind the messages.
    pub high_contrast: bool,
    /// Nothing moves on its own.
    pub reduce_motion: bool,
    /// The message log's text size, against its normal one.
    pub text_scale: f32,
}

impl Look {
    pub fn palette(self) -> &'static Palette {
        match (self.high_contrast, self.dark) {
            (false, dark) => theme::palette_with(dark, self.accent),
            (true, false) => &contrast::HIGH_LIGHT,
            (true, true) => &contrast::HIGH_DARK,
        }
    }
}

/// The part of [`Look`] kept on the context, and the desktop's accent for the stock one.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Choices {
    pub accent: Accent,
    pub desktop_accent: Option<[u8; 3]>,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    /// A weak device or a software renderer ([`set_light`]).
    pub light: bool,
}

fn choices_id() -> Id {
    Id::unique("zalor-look-choices")
}

pub(crate) fn choices(ctx: &Context) -> Choices {
    ctx.data(|d| d.get_temp(choices_id())).unwrap_or_default()
}

/// Changes the choices and, if that changed anything, both themes with them.
pub(crate) fn choose(ctx: &Context, change: impl FnOnce(&mut Choices)) {
    let before = choices(ctx);
    let mut after = before;
    change(&mut after);
    if after != before {
        ctx.data_mut(|d| d.insert_temp(choices_id(), after));
        theme::restyle(ctx);
        ctx.request_repaint();
    }
}

/// High contrast and reduced motion, from the settings or the desktop.
pub fn set_access(ctx: &Context, high_contrast: bool, reduce_motion: bool) {
    choose(ctx, |c| {
        c.high_contrast = high_contrast;
        c.reduce_motion = reduce_motion;
    });
}

/// Draws as little as it can, for a weak device or a software renderer: nothing moves on its
/// own, no shadows, and text is rendered the cheap way.
pub fn set_light(ctx: &Context) {
    choose(ctx, |c| c.light = true);
}

/// Whether nothing should move on its own.
pub(crate) fn reduced_motion(ctx: &Context) -> bool {
    let c = choices(ctx);
    c.reduce_motion || c.light
}

/// The look in force, in the light or the dark theme.
pub fn of(ctx: &Context, dark: bool) -> Look {
    let c = choices(ctx);
    Look {
        dark,
        accent: c.accent,
        high_contrast: c.high_contrast,
        reduce_motion: c.reduce_motion,
        text_scale: crate::chat_prefs::message_scale(ctx),
    }
}

#[derive(Clone, Default)]
struct Shown {
    density: Density,
    backdrop: Backdrop,
    chats: Arc<ChatBackdrops>,
}

fn id() -> Id {
    Id::unique("zalor-look")
}

/// Hands the chat choices to the widgets (each frame, before they are drawn).
pub(crate) fn set(ctx: &Context, look: &LookPrefs, chats: &Arc<ChatBackdrops>) {
    let shown = Shown {
        density: look.density,
        backdrop: look.backdrop.clone(),
        chats: chats.clone(),
    };
    ctx.data_mut(|d| d.insert_temp(id(), shown));
}

pub(crate) fn density(ctx: &Context) -> Density {
    ctx.data(|d| d.get_temp::<Shown>(id()).map(|s| s.density))
        .unwrap_or_default()
}

/// What is behind the messages of `conv`: its own choice, else the one for all chats. High
/// contrast has nothing behind them.
pub(crate) fn backdrop_of(ctx: &Context, conv: &str) -> Backdrop {
    if choices(ctx).high_contrast {
        return Backdrop::Default;
    }
    ctx.data(|d| {
        d.get_temp::<Shown>(id())
            .map(|s| s.chats.get(conv).cloned().unwrap_or(s.backdrop))
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_keeps_its_own_backdrop_and_the_rest_follow_all_chats() {
        let ctx = Context::default();
        assert_eq!(backdrop_of(&ctx, "u:1"), Backdrop::Default);
        let look = LookPrefs {
            backdrop: Backdrop::Colour(1),
            density: Density::Comfortable,
            ..LookPrefs::default()
        };
        let chats = Arc::new([("u:1".to_owned(), Backdrop::Pattern(2))].into());
        set(&ctx, &look, &chats);
        assert_eq!(backdrop_of(&ctx, "u:1"), Backdrop::Pattern(2));
        assert_eq!(backdrop_of(&ctx, "u:2"), Backdrop::Colour(1));
        assert_eq!(density(&ctx), Density::Comfortable);
    }

    #[test]
    fn a_picture_path_is_not_printed() {
        let b = Backdrop::Picture {
            path: "/home/lan/secret.jpg".into(),
            dim: 40,
        };
        assert!(!format!("{b:?}").contains("lan"));
        let json = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Backdrop>(&json).unwrap(), b);
    }

    #[test]
    fn old_settings_without_a_look_get_the_defaults() {
        let look: LookPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(look, LookPrefs::default());
        assert_eq!(look.density, Density::Compact);
    }

    #[test]
    fn high_contrast_wins_over_the_accent_and_the_backdrop() {
        let ctx = Context::default();
        theme::apply(&ctx);
        let look = LookPrefs {
            accent: Accent::Rose,
            backdrop: Backdrop::Colour(1),
            ..LookPrefs::default()
        };
        set(&ctx, &look, &Arc::default());
        theme::use_accent(&ctx, look.accent);
        theme::apply_accent(&ctx, Some([1, 2, 3]));
        set_access(&ctx, true, true);
        for (which, dark, want) in [
            (egui::Theme::Light, false, &contrast::HIGH_LIGHT),
            (egui::Theme::Dark, true, &contrast::HIGH_DARK),
        ] {
            let now = of(&ctx, dark);
            assert_eq!(now.palette(), want);
            assert_eq!((now.accent, now.reduce_motion), (Accent::Rose, true));
            let style = ctx.style_of(which);
            assert_eq!(style.visuals.hyperlink_color, want.primary);
            assert_eq!(
                style.visuals.widgets.noninteractive.fg_stroke.color,
                want.text
            );
            assert_eq!(style.animation_time, 0.0);
        }
        assert_eq!(backdrop_of(&ctx, "u:1"), Backdrop::Default);

        set_access(&ctx, false, false);
        assert_eq!(
            of(&ctx, false).palette(),
            theme::palette_with(false, Accent::Rose)
        );
        assert_eq!(backdrop_of(&ctx, "u:1"), Backdrop::Colour(1));
        let style = ctx.style_of(egui::Theme::Light);
        assert_eq!(style.animation_time, egui::Style::default().animation_time);
        assert_eq!(style.visuals.widgets.noninteractive.bg_stroke.width, 1.0);
    }

    #[test]
    fn a_light_window_moves_nothing_casts_no_shadow_and_hints_no_text() {
        let ctx = Context::default();
        theme::apply(&ctx);
        set_light(&ctx);
        // A change of the accent or the theme restyles: it stays light.
        theme::apply_accent(&ctx, Some([1, 2, 3]));
        for which in [egui::Theme::Light, egui::Theme::Dark] {
            let style = ctx.style_of(which);
            assert_eq!(style.animation_time, 0.0);
            assert_eq!(style.visuals.window_shadow, egui::Shadow::NONE);
            assert_eq!(style.visuals.popup_shadow, egui::Shadow::NONE);
            let text = style.visuals.text_options;
            assert!(!text.font_hinting && !text.subpixel_binning);
        }
        assert!(reduced_motion(&ctx));
        // What is loading does not ask for frame after frame.
        let mut asked = Vec::new();
        for _ in 0..5 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::components::loading::show(ui, None);
            });
            out.textures_delta.clear();
            asked.push(crate::ui_tests::perf_tests::repaint_requested(&out));
        }
        assert_eq!(asked.last(), Some(&false), "{asked:?}");
    }
}
