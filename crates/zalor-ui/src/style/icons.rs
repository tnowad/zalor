//! Phosphor Icons (regular weight, MIT) code points used by zalor.
//!
//! The icon font is installed by [`crate::fonts::install`] as the last proportional fallback, so
//! these strings render inline in any text (`format!("{} Search", icons::MAGNIFYING_GLASS)`).
//! Names and code points match <https://phosphoricons.com> and the egui-phosphor crate. Add new
//! icons here and to `ALL` (test-only); a test checks that the font has every one.

pub const DOTS_SIX_VERTICAL: &str = "\u{EAE2}";
pub const PICTURE_IN_PICTURE: &str = "\u{E64C}";
pub const HEART: &str = "\u{E2A8}";
pub const CHAT_CIRCLE: &str = "\u{E168}";
pub const CHAT_CIRCLE_DOTS: &str = "\u{E16C}";
pub const CHAT_CIRCLE_TEXT: &str = "\u{E16E}";
pub const TAG_SIMPLE: &str = "\u{E47A}";
pub const ALARM: &str = "\u{E006}";
pub const CARET_DOUBLE_DOWN: &str = "\u{E126}";
pub const CARET_DOUBLE_UP: &str = "\u{E12C}";
pub const ADDRESS_BOOK: &str = "\u{E6F8}";
pub const GEAR_SIX: &str = "\u{E272}";
pub const CLOUD: &str = "\u{E1AA}";
pub const FOLDER: &str = "\u{E24A}";
pub const BRIEFCASE: &str = "\u{E0EE}";
pub const MAGNIFYING_GLASS: &str = "\u{E30C}";
pub const USER_PLUS: &str = "\u{E4D0}";
pub const PLUS: &str = "\u{E3D4}";
pub const USERS: &str = "\u{E4D6}";
pub const USERS_THREE: &str = "\u{E68E}";
pub const USER: &str = "\u{E4C2}";
pub const PHONE: &str = "\u{E3B8}";
pub const PHONE_X: &str = "\u{E3C4}";
pub const VIDEO_CAMERA: &str = "\u{E4DA}";
pub const SIDEBAR_SIMPLE: &str = "\u{EC24}";
pub const PUSH_PIN: &str = "\u{E3E2}";
pub const BELL: &str = "\u{E0CE}";
pub const BELL_SLASH: &str = "\u{E0D4}";
pub const SMILEY: &str = "\u{E436}";
pub const STICKER: &str = "\u{E5AC}";
pub const IMAGE: &str = "\u{E2CA}";
pub const PAPERCLIP: &str = "\u{E39A}";
pub const IDENTIFICATION_CARD: &str = "\u{E2C8}";
pub const SELECTION: &str = "\u{E69A}";
pub const TEXT_AA: &str = "\u{E6EE}";
pub const LIGHTNING: &str = "\u{E2DE}";
pub const CHECK: &str = "\u{E182}";
pub const CHECKS: &str = "\u{E53A}";
pub const CARET_DOWN: &str = "\u{E136}";
pub const CARET_UP: &str = "\u{E13C}";
pub const CARET_LEFT: &str = "\u{E138}";
pub const CARET_RIGHT: &str = "\u{E13A}";
pub const DOTS_THREE: &str = "\u{E1FE}";
pub const THUMBS_UP: &str = "\u{E48E}";
pub const PAPER_PLANE_RIGHT: &str = "\u{E396}";
pub const ARROW_CLOCKWISE: &str = "\u{E036}";
pub const X: &str = "\u{E4F6}";
pub const DOWNLOAD_SIMPLE: &str = "\u{E20C}";
pub const FILE: &str = "\u{E230}";
pub const PLAY: &str = "\u{E3D0}";
pub const LINK: &str = "\u{E2E2}";
pub const CLOCK: &str = "\u{E19A}";
pub const WARNING_CIRCLE: &str = "\u{E4E2}";
pub const LOCK: &str = "\u{E2FA}";
pub const SIGN_OUT: &str = "\u{E42A}";
pub const INFO: &str = "\u{E2CE}";
pub const MICROPHONE: &str = "\u{E326}";
pub const MICROPHONE_SLASH: &str = "\u{E328}";
pub const VIDEO: &str = "\u{E740}";
pub const CIRCLE_NOTCH: &str = "\u{EB44}";
pub const WIFI_SLASH: &str = "\u{E4F2}";
pub const PENCIL_SIMPLE: &str = "\u{E3B4}";
// Message content (docs/re/message-types.md).
pub const MAP_PIN: &str = "\u{E316}";
pub const BANK: &str = "\u{E0B4}";
pub const CHART_BAR: &str = "\u{E150}";
pub const CALENDAR_BLANK: &str = "\u{E10A}";
pub const QUESTION: &str = "\u{E3E8}";
pub const LIST_CHECKS: &str = "\u{EADC}";
pub const MAGNIFYING_GLASS_PLUS: &str = "\u{E310}";
pub const MAGNIFYING_GLASS_MINUS: &str = "\u{E30E}";
pub const ARROW_SQUARE_OUT: &str = "\u{E5DE}";
pub const SQUARES_FOUR: &str = "\u{E464}";
pub const FLOPPY_DISK: &str = "\u{E248}";
pub const WAVEFORM: &str = "\u{E802}";
pub const ARROW_BEND_UP_LEFT: &str = "\u{E024}";
pub const STAR: &str = "\u{E46A}";
pub const STOPWATCH: &str = "\u{E492}";
pub const STOP: &str = "\u{E46C}";
// The video player.
pub const PAUSE: &str = "\u{E39E}";
pub const SPEAKER_HIGH: &str = "\u{E44A}";
pub const SPEAKER_X: &str = "\u{E45C}";
pub const ARROWS_OUT_SIMPLE: &str = "\u{E0A6}";
pub const ARROWS_IN_SIMPLE: &str = "\u{E09E}";

/// Every icon above, for the coverage test.
#[cfg(test)]
pub const ALL: &[(&str, &str)] = &[
    ("CHAT_CIRCLE", CHAT_CIRCLE),
    ("PAUSE", PAUSE),
    ("SPEAKER_HIGH", SPEAKER_HIGH),
    ("SPEAKER_X", SPEAKER_X),
    ("ARROWS_OUT_SIMPLE", ARROWS_OUT_SIMPLE),
    ("ARROWS_IN_SIMPLE", ARROWS_IN_SIMPLE),
    ("DOTS_SIX_VERTICAL", DOTS_SIX_VERTICAL),
    ("CHAT_CIRCLE_DOTS", CHAT_CIRCLE_DOTS),
    ("CHAT_CIRCLE_TEXT", CHAT_CIRCLE_TEXT),
    ("TAG_SIMPLE", TAG_SIMPLE),
    ("ALARM", ALARM),
    ("CARET_DOUBLE_DOWN", CARET_DOUBLE_DOWN),
    ("CARET_DOUBLE_UP", CARET_DOUBLE_UP),
    ("ADDRESS_BOOK", ADDRESS_BOOK),
    ("GEAR_SIX", GEAR_SIX),
    ("CLOUD", CLOUD),
    ("FOLDER", FOLDER),
    ("BRIEFCASE", BRIEFCASE),
    ("MAGNIFYING_GLASS", MAGNIFYING_GLASS),
    ("USER_PLUS", USER_PLUS),
    ("PLUS", PLUS),
    ("USERS", USERS),
    ("USERS_THREE", USERS_THREE),
    ("USER", USER),
    ("PHONE", PHONE),
    ("PHONE_X", PHONE_X),
    ("VIDEO_CAMERA", VIDEO_CAMERA),
    ("SIDEBAR_SIMPLE", SIDEBAR_SIMPLE),
    ("HEART", HEART),
    ("PUSH_PIN", PUSH_PIN),
    ("BELL", BELL),
    ("BELL_SLASH", BELL_SLASH),
    ("SMILEY", SMILEY),
    ("STICKER", STICKER),
    ("IMAGE", IMAGE),
    ("PAPERCLIP", PAPERCLIP),
    ("IDENTIFICATION_CARD", IDENTIFICATION_CARD),
    ("SELECTION", SELECTION),
    ("TEXT_AA", TEXT_AA),
    ("LIGHTNING", LIGHTNING),
    ("CHECK", CHECK),
    ("CHECKS", CHECKS),
    ("CARET_DOWN", CARET_DOWN),
    ("PICTURE_IN_PICTURE", PICTURE_IN_PICTURE),
    ("CARET_UP", CARET_UP),
    ("CARET_LEFT", CARET_LEFT),
    ("CARET_RIGHT", CARET_RIGHT),
    ("DOTS_THREE", DOTS_THREE),
    ("THUMBS_UP", THUMBS_UP),
    ("PAPER_PLANE_RIGHT", PAPER_PLANE_RIGHT),
    ("ARROW_CLOCKWISE", ARROW_CLOCKWISE),
    ("LOCK", LOCK),
    ("X", X),
    ("DOWNLOAD_SIMPLE", DOWNLOAD_SIMPLE),
    ("FILE", FILE),
    ("PLAY", PLAY),
    ("LINK", LINK),
    ("CLOCK", CLOCK),
    ("WARNING_CIRCLE", WARNING_CIRCLE),
    ("SIGN_OUT", SIGN_OUT),
    ("INFO", INFO),
    ("MICROPHONE", MICROPHONE),
    ("MICROPHONE_SLASH", MICROPHONE_SLASH),
    ("VIDEO", VIDEO),
    ("CIRCLE_NOTCH", CIRCLE_NOTCH),
    ("WIFI_SLASH", WIFI_SLASH),
    ("PENCIL_SIMPLE", PENCIL_SIMPLE),
    ("MAP_PIN", MAP_PIN),
    ("BANK", BANK),
    ("CHART_BAR", CHART_BAR),
    ("CALENDAR_BLANK", CALENDAR_BLANK),
    ("QUESTION", QUESTION),
    ("LIST_CHECKS", LIST_CHECKS),
    ("MAGNIFYING_GLASS_PLUS", MAGNIFYING_GLASS_PLUS),
    ("MAGNIFYING_GLASS_MINUS", MAGNIFYING_GLASS_MINUS),
    ("ARROW_SQUARE_OUT", ARROW_SQUARE_OUT),
    ("SQUARES_FOUR", SQUARES_FOUR),
    ("FLOPPY_DISK", FLOPPY_DISK),
    ("WAVEFORM", WAVEFORM),
    ("ARROW_BEND_UP_LEFT", ARROW_BEND_UP_LEFT),
    ("STAR", STAR),
    ("STOPWATCH", STOPWATCH),
    ("STOP", STOP),
];
