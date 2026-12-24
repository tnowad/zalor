//! Emoji and stickers: drawing them, their pickers and the sticker store.

pub(crate) mod emoji_art;
pub(crate) mod emoji_data;
pub(crate) mod emoji_picker;
pub(crate) mod emoji_vi;
pub(crate) mod gif_anim;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod maker;
pub(crate) mod own;
pub(crate) mod sticker_pack_dialog;
pub(crate) mod sticker_store_dialog;
pub(crate) mod sticker_view;
#[cfg(test)]
mod tests;
