//! [`State`]'s attachments, stickers, downloads and fetched media.

pub(super) mod attach;
mod files;
pub use files::limit_held_media;
mod stickers;
mod transfer;

use super::{Media, State, VideoLoad};
