//! How the chat looks, as the user chose it: accent colour, message density and what is behind
//! the messages. The app hands it to the widgets every frame ([`set`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Context, Id, Vec2, vec2};
use serde::{Deserialize, Serialize};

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
    /// An index into [`crate::chat_bg::COLOURS`].
    Colour(u8),
    /// An index into [`crate::chat_bg::GRADIENTS`].
    Gradient(u8),
    /// An index into [`crate::chat_bg::PATTERNS`].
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

/// The look of every chat (`settings.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub accent: Accent,
    pub density: Density,
    pub backdrop: Backdrop,
}

/// The chats with a backdrop of their own, by conversation id.
pub type ChatBackdrops = BTreeMap<String, Backdrop>;

#[derive(Clone, Default)]
struct Shown {
    density: Density,
    backdrop: Backdrop,
    chats: Arc<ChatBackdrops>,
}

fn id() -> Id {
    Id::unique("zalor-look")
}

/// Hands the choices to the widgets (each frame, before they are drawn).
pub(crate) fn set(ctx: &Context, look: &Look, chats: &Arc<ChatBackdrops>) {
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

/// What is behind the messages of `conv`: its own choice, else the one for all chats.
pub(crate) fn backdrop_of(ctx: &Context, conv: &str) -> Backdrop {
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
        let look = Look {
            backdrop: Backdrop::Colour(1),
            density: Density::Comfortable,
            ..Look::default()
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
        let look: Look = serde_json::from_str("{}").unwrap();
        assert_eq!(look, Look::default());
        assert_eq!(look.density, Density::Compact);
    }
}
