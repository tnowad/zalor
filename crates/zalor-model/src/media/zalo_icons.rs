//! Zalo PC's own icons, as an optional set on the user's machine.
//!
//! The artwork is VNG's: none of it is in zalor. `zalor icons extract <Zalo install>` copies it
//! from the user's local client into zalor's data directory, and the app draws it when it is
//! there. This module is what the two agree on: the file names, and which of Zalo's glyphs
//! stands for which of zalor's icons. Everything not listed keeps its Phosphor glyph.
//!
//! The monochrome icons are one TrueType font (Zalo's icon font with a new character map), keyed
//! by the Phosphor code points zalor already writes, so text colour, size and fallback work as for
//! any glyph. The coloured file-type icons are PNGs.

/// Directory of the set, inside zalor's data directory.
pub const DIR: &str = "zalo-icons";
/// The icon font inside [`DIR`].
pub const FONT: &str = "icons.ttf";
/// What was extracted, for the user (the app does not read it).
pub const MANIFEST: &str = "manifest.json";
/// Zalo PC's reaction burst inside [`DIR`] ([`crate::reaction_burst::BurstArt`]).
pub const BURST: &str = "reaction-burst.json";
/// Directory of the file-type pictures inside [`DIR`], `<kind>.png`.
pub const FILES: &str = "files";
/// Side of the extracted file-type pictures, in pixels (designed at 48).
pub const FILE_PIXELS: u32 = 192;

/// Code points for pictures Phosphor has no glyph for, where zalor draws shapes by hand: only
/// the Zalo font has them, so "the font has it" decides between the two.
pub const CHAT_FILLED: char = '\u{F8E0}';
/// My Cloud, a cloud with a "Z".
pub const CLOUD_Z: char = '\u{F8E1}';
/// "Add members" / "create group".
pub const USERS_PLUS: char = '\u{F8E2}';
/// The info-panel toggle of the conversation header.
pub const PANEL_TOGGLE: char = '\u{F8E3}';

/// `(zalor's name, code point zalor draws, glyph name in Zalo's icon font)`.
///
/// Names are the constants of `zalor_ui::icons` (and of the smaller per-module lists).
pub const GLYPHS: &[(&str, char, &str)] = &[
    // Rail and chat list.
    ("CHAT_CIRCLE_TEXT", '\u{E16E}', "Message_28_Line"),
    ("CHAT_FILLED", CHAT_FILLED, "Message_28_Filled"),
    ("ADDRESS_BOOK", '\u{E6F8}', "Contact_28_Line"),
    ("STAR", '\u{E46A}', "Star_24_Line"),
    ("LIST_CHECKS", '\u{EADC}', "Todo_24_Line"),
    ("GEAR_SIX", '\u{E272}', "Setting_24_Line"),
    ("BRIEFCASE", '\u{E0EE}', "Biztool_28_Line"),
    ("CLOUD", '\u{E1AA}', "Cloud_24_Line"),
    ("CLOUD_Z", CLOUD_Z, "zCloud_24_Line"),
    ("FOLDER", '\u{E24A}', "Folder_24_Line"),
    ("SIDEBAR_SIMPLE", '\u{EC24}', "Sidebar_24_Line"),
    ("PANEL_TOGGLE", PANEL_TOGGLE, "Sidebar_24_Line"),
    ("MAGNIFYING_GLASS", '\u{E30C}', "Search_24_Line"),
    ("USER_PLUS", '\u{E4D0}', "AddUser_24_Line"),
    ("USERS_PLUS", USERS_PLUS, "Group_Create_24_Line"),
    ("USERS", '\u{E4D6}', "Group_List_24_Line"),
    ("USERS_THREE", '\u{E68E}', "Group_24_Line"),
    ("USER", '\u{E4C2}', "User_24_Line"),
    ("PUSH_PIN", '\u{E3E2}', "Pin_24_Line"),
    ("BELL", '\u{E0CE}', "Notif_On_24_Line"),
    ("BELL_SLASH", '\u{E0D4}', "Notif_Off_24_Line"),
    ("TAG_SIMPLE", '\u{E47A}', "Tag_24_Line"),
    ("CHECK", '\u{E182}', "Check_24_Line"),
    ("CHECKS", '\u{E53A}', "Duo_Check_24_Line"),
    // Conversation header and calls.
    ("PHONE", '\u{E3B8}', "Call_24_Line"),
    ("VIDEO_CAMERA", '\u{E4DA}', "icon-outline-video"),
    ("MICROPHONE", '\u{E326}', "Mic_24_Line"),
    ("MICROPHONE_SLASH", '\u{E328}', "Mic-off_24_Filled"),
    // Composer.
    ("SMILEY", '\u{E436}', "Emoji_24_Line"),
    ("STICKER", '\u{E5AC}', "Sticker_24_Line"),
    ("IMAGE", '\u{E2CA}', "Photo_24_Line"),
    ("PAPERCLIP", '\u{E39A}', "Attach_24_Line"),
    ("IDENTIFICATION_CARD", '\u{E2C8}', "Namecard_24_Line"),
    ("SELECTION", '\u{E69A}', "Screenshot_24_Line"),
    ("TEXT_AA", '\u{E6EE}', "TextFormat_24_Line"),
    ("LIGHTNING", '\u{E2DE}', "Quickmsg_24_Line"),
    ("DOTS_THREE", '\u{E1FE}', "More_24_Line"),
    ("PAPER_PLANE_RIGHT", '\u{E396}', "Sent-msg_24_Line"),
    ("ALARM", '\u{E006}', "Reminder_24_Line"),
    ("CHART_BAR", '\u{E150}', "Poll_24_Line"),
    ("BANK", '\u{E0B4}', "Bank_24_Line"),
    ("TEXT_B", '\u{E5BE}', "Bold_24_Line"),
    ("TEXT_ITALIC", '\u{E5C0}', "Italic_24_Line"),
    ("TEXT_UNDERLINE", '\u{E5C4}', "Underline_24_Line"),
    ("TEXT_STRIKETHROUGH", '\u{E5C2}', "Strikethrough_24_Line"),
    ("ERASER", '\u{E21E}', "Erase_24_Line"),
    ("LIST_BULLETS", '\u{E2F2}', "Bullet-list_24_Line"),
    ("LIST_NUMBERS", '\u{E2F6}', "Number-list_24_Line"),
    ("TEXT_INDENT", '\u{EA1E}', "Increase-indent_24_Line"),
    ("TEXT_OUTDENT", '\u{EA1C}', "Descrease-indent_24_Line"),
    ("ARROW_U_UP_LEFT", '\u{E08A}', "Undo_24_Line"),
    ("ARROW_U_UP_RIGHT", '\u{E08C}', "Redo_24_Line"),
    ("CLOCK_COUNTER_CLOCKWISE", '\u{E1A0}', "TimeSync_24_Line"),
    ("QUOTES", '\u{E660}', "Quote_24_Line"),
    ("AT", '\u{E0AC}', "Mention_24_Line"),
    // Message actions and message content.
    ("ARROW_BEND_UP_LEFT", '\u{E024}', "Quote_24_Line"),
    ("ARROW_BEND_UP_RIGHT", '\u{E026}', "Share_24_Line"),
    ("COPY", '\u{E1CA}', "Copy_24_Line"),
    ("TRASH", '\u{E4A6}', "Trash_24_Line"),
    ("DOWNLOAD_SIMPLE", '\u{E20C}', "Download_24_Line"),
    ("LINK", '\u{E2E2}', "Link_24_Line"),
    ("FILE", '\u{E230}', "File_24_Line"),
    ("MAP_PIN", '\u{E316}', "icon-outline-location"),
    ("CALENDAR_BLANK", '\u{E10A}', "outline-calendar"),
    ("QUESTION", '\u{E3E8}', "icon-outline-ask"),
    ("CLOCK", '\u{E19A}', "Clock_24_Line"),
    ("STOPWATCH", '\u{E492}', "Stopwatch_24_Line"),
    ("CLOUD_CHECK", '\u{E1B0}', "CloudSuccess_24_Line"),
    ("VIDEO", '\u{E740}', "Video_24_Line"),
    ("WAVEFORM", '\u{E802}', "Wavesound"),
    // Viewers and players.
    ("PLAY", '\u{E3D0}', "Play_24_Filled"),
    ("PAUSE", '\u{E39E}', "Pause_24_Filled"),
    ("SPEAKER_HIGH", '\u{E44A}', "Speaker_s2_24_Filled"),
    ("SPEAKER_X", '\u{E45C}', "SpeakerOff_24_Filled"),
    ("ARROWS_OUT_SIMPLE", '\u{E0A6}', "Expand_24_Line"),
    ("ARROWS_IN_SIMPLE", '\u{E09E}', "Collapse_24_Line"),
    ("ARROW_SQUARE_OUT", '\u{E5DE}', "Extend_24_Line"),
    ("ARROW_CLOCKWISE", '\u{E036}', "Clockwise_24_Line"),
    (
        "ARROW_COUNTER_CLOCKWISE",
        '\u{E038}',
        "CounterClockwise_24_Line",
    ),
    ("MAGNIFYING_GLASS_PLUS", '\u{E310}', "Zoomin_24_Line"),
    ("MAGNIFYING_GLASS_MINUS", '\u{E30E}', "ZoomOut_24_Line"),
    // Dialogs, settings, group administration, common.
    ("CAMERA", '\u{E10E}', "Camera_24_Line"),
    ("KEY", '\u{E2D6}', "Key_24_Line"),
    ("PROHIBIT", '\u{E3E0}', "Block_24_Line"),
    ("PENCIL_SIMPLE", '\u{E3B4}', "Edit_2_24_Line"),
    ("LOCK", '\u{E2FA}', "Lock_24_Line"),
    ("SIGN_OUT", '\u{E42A}', "Exit_24_Line"),
    ("INFO", '\u{E2CE}', "Info_24_Line"),
    ("WARNING_CIRCLE", '\u{E4E2}', "Warning_Circle_24_Line"),
    ("WIFI_SLASH", '\u{E4F2}', "Connection_Lost_24_Line"),
    ("X", '\u{E4F6}', "Close_24_Line"),
    ("CARET_UP", '\u{E13C}', "Chevron_Up_24_Line"),
    ("CARET_DOWN", '\u{E136}', "Chevron_Down_24_Line"),
    ("CARET_LEFT", '\u{E138}', "Chevron_Left_24_Line"),
    ("CARET_RIGHT", '\u{E13A}', "Chevron_Right_24_Line"),
    (
        "CARET_DOUBLE_DOWN",
        '\u{E126}',
        "Chevron_Double_Down_32_Line",
    ),
    ("CARET_DOUBLE_UP", '\u{E12C}', "Chevron_Double_Up_32_Line"),
];

/// `(kind, file name without hash and extension in Zalo PC's `assets/`)` of the coloured
/// file-type icons.
pub const FILE_ICONS: &[(&str, &str)] = &[
    ("pdf", "File_Pdf_48_Colored"),
    ("word", "File_Word_48_Colored"),
    ("excel", "File_Excel_48_Colored"),
    ("powerpoint", "File_Powerpoint_48_Colored"),
    ("zip", "File_Zip_48_Colored"),
    ("txt", "File_Txt_48_Colored"),
    ("image", "File_Image_48_Colored"),
    ("video", "File_Mov_48_Colored"),
    ("music", "File_Music_48_Colored"),
    ("xml", "File_Xml_48_Colored"),
    ("code", "File_Code_48_Colored"),
    ("system", "File_System_48_Colored"),
    ("dmg", "File_Dmg_48_Colored"),
    ("sketch", "File_Sketch_48_Colored"),
    ("pts", "File_Pts_48_Colored"),
    ("ai", "File_Ai_48_Colored"),
    ("folder", "File_Folder_48_Colored"),
    ("other", "File_Empty_48_Colored"),
];

/// The [`FILE_ICONS`] kind of a lower-case file extension; `other` when none fits.
pub fn file_kind(ext: &str) -> &'static str {
    match ext {
        "pdf" => "pdf",
        "doc" | "docx" | "docm" | "odt" | "rtf" => "word",
        "xls" | "xlsx" | "xlsm" | "csv" | "ods" => "excel",
        "ppt" | "pptx" | "pps" | "ppsx" | "odp" => "powerpoint",
        "zip" | "rar" | "7z" | "gz" | "tar" | "bz2" | "xz" => "zip",
        "txt" | "log" | "md" => "txt",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "svg" => "image",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "3gp" => "video",
        "mp3" | "aac" | "m4a" | "wav" | "ogg" | "flac" | "amr" => "music",
        "xml" => "xml",
        "c" | "h" | "cpp" | "cs" | "java" | "js" | "ts" | "py" | "rs" | "go" | "php" | "rb"
        | "sh" | "css" | "html" | "htm" | "json" | "sql" => "code",
        "exe" | "msi" | "bat" | "dll" | "sys" => "system",
        "dmg" => "dmg",
        "sketch" => "sketch",
        "pts" => "pts",
        "ai" => "ai",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_code_point_is_mapped_once() {
        let mut seen = HashSet::new();
        for (name, c, _) in GLYPHS {
            assert!(seen.insert(*c), "{name} repeats a code point");
            assert!(
                ('\u{E000}'..='\u{F8FF}').contains(c),
                "{name} is not private use"
            );
        }
    }

    #[test]
    fn every_extension_kind_has_an_icon() {
        for ext in [
            "pdf", "docx", "csv", "pptx", "7z", "md", "png", "mov", "mp3", "xml", "rs", "exe",
            "dmg", "sketch", "pts", "ai", "", "bin",
        ] {
            let kind = file_kind(ext);
            assert!(FILE_ICONS.iter().any(|(k, _)| *k == kind), "{ext}");
        }
    }
}
