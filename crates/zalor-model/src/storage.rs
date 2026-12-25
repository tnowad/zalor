//! Data and storage management, the pure part: the "Files" preferences (auto-download, the folder
//! files are saved in, the extensions that open without asking), the figures a storage scan
//! reports, and the conversation list of the "review and clean up" page.
//!
//! Behaviour and defaults follow the Zalo PC 26.12.10 bundle; `docs/re/storage-management.md` lists
//! every rule with where it was read. Scanning and deleting are the app's (`zalor-backend`, `storage.rs`);
//! this module has no I/O.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::domain::AttachmentKind;
use crate::file_types;
use crate::ids::ConvId;

/// Photos, files, videos and voice messages up to this size are downloaded ahead of time when
/// auto-download is on (`STR_FILES_CONF_SEC_AUTO_DOWNLOAD_ENABLE`: "under 30MB"; the bundle's
/// `predownload_max_file_size` is 31457280).
pub const AUTO_DOWNLOAD_SIZES_MB: [u32; 3] = [10, 30, 100];
/// Android's rule: chats with one person and groups of at most this many members.
pub const AUTO_DOWNLOAD_GROUP_MEMBERS: i64 = 20;
/// The default size limit.
pub const AUTO_DOWNLOAD_MAX_BYTES: u64 = 30 * 1024 * 1024;

/// File types that are never downloaded ahead of time (`new_zrf.blacklist_file_extensions`).
pub const AUTO_DOWNLOAD_SKIPPED: &[&str] = &["zip"];

/// A character that reorders the text around it, so `fdp.exe` can read as `exe.pdf`.
fn bidi(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The most characters [`system_text`] keeps: more than a notification shows.
const SYSTEM_TEXT_CHARS: usize = 400;

/// `text` from outside as a line the system draws (a window title, a notification): without
/// the characters that reorder what is around them (the app's own name and buttons included),
/// without control characters, and of a bounded length.
#[must_use]
pub fn system_text(text: &str) -> String {
    text.chars()
        .filter(|c| !bidi(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SYSTEM_TEXT_CHARS)
        .collect()
}

/// Whether Windows takes `name` for a device rather than a file, extension or not.
fn windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            let mut n = n.chars();
            matches!(n.next(), Some('0'..='9' | '¹' | '²' | '³')) && n.next().is_none()
        });
    numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
}

/// The file name a received file is saved and opened under. A sender picks `name`, so it must
/// stay one path component and mean the same to the file system as to [`extension_of`]:
/// separators, reserved and bidirectional-override characters are replaced, leading and
/// trailing dots and spaces dropped (Windows drops trailing ones, turning `a.exe.` into
/// `a.exe`), and the length capped, keeping the extension.
pub fn disk_name(name: &str) -> String {
    let edge = |c: char| c == '.' || c.is_whitespace();
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() || bidi(c) => '_',
            c => c,
        })
        .collect();
    let name = cleaned.trim_matches(edge);
    // Prefixed before the cut, so that a name already made safe is not cut again.
    let device = if windows_device(name) { "_" } else { "" };
    let name = capped(&format!("{device}{name}"));
    if name.is_empty() {
        "download".to_owned()
    } else {
        name
    }
}

/// The longest file name, in characters and in bytes. File systems count bytes (255 on Linux and
/// Android): what is left over is for the " (n)" of a name already taken.
const MAX_NAME_CHARS: usize = 150;
const MAX_NAME_BYTES: usize = 200;
/// The longest extension that a long name keeps; real ones are far shorter.
const MAX_EXTENSION_CHARS: usize = 32;
/// The extension of a long name whose own is too long to keep. It is not one that opens
/// without asking.
const UNKNOWN_EXTENSION: &str = "unknown";

/// `name` within both limits. The stem is cut, between characters as a reader sees them (a
/// letter keeps its marks, an emoji stays whole), and the extension kept. A cut never makes a
/// new extension: one too long to keep becomes [`UNKNOWN_EXTENSION`].
fn capped(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES && name.chars().count() <= MAX_NAME_CHARS {
        return name.to_owned();
    }
    let edge = |c: char| c == '.' || c.is_whitespace();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if ext.chars().count() <= MAX_EXTENSION_CHARS => (stem, Some(ext)),
        Some((stem, _)) => (stem, Some(UNKNOWN_EXTENSION)),
        None => (name, None),
    };
    let suffix = ext.map(|ext| format!(".{ext}")).unwrap_or_default();
    let mut chars = MAX_NAME_CHARS - suffix.chars().count();
    let mut bytes = MAX_NAME_BYTES - suffix.len();
    let mut end = 0;
    for grapheme in stem.graphemes(true) {
        let count = grapheme.chars().count();
        if count > chars || grapheme.len() > bytes {
            break;
        }
        chars -= count;
        bytes -= grapheme.len();
        end += grapheme.len();
    }
    // The cut can leave a dot or a space at the end.
    let stem = stem[..end].trim_end_matches(edge);
    let stem = if stem.is_empty() { "download" } else { stem };
    format!("{stem}{suffix}")
}

pub use crate::file_types::keeps_name_in_export;

/// `name` as the question before opening a file shows it: the name the file gets on disk, with
/// characters nobody sees made visible and runs of spaces closed up, so that an ending cannot
/// be pushed out of sight.
pub fn shown_name(name: &str) -> String {
    let unseen = |c: char| {
        matches!(
            c,
            '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
                | '\u{180e}' | '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}' | '\u{2800}'
                | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        )
    };
    let mut shown = String::new();
    for c in disk_name(name).chars() {
        let c = if unseen(c) { '_' } else { c };
        if !c.is_whitespace() {
            shown.push(c);
        } else if !shown.ends_with(' ') {
            shown.push(' ');
        }
    }
    shown
}

/// The lower-case extension of `name` without the dot; empty when there is none.
pub fn extension_of(name: &str) -> String {
    name.rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.contains(['/', '\\']))
        .map(|(_, ext)| ext.trim().to_lowercase())
        .unwrap_or_default()
}

/// What opening a file should do.
#[derive(Clone, PartialEq, Eq)]
pub enum OpenCheck {
    /// Open it.
    Open,
    /// Ask first: the extension is not in the list of safe ones nor trusted by the user.
    /// `ext` is the extension the "Always open ..." box would trust.
    Confirm { ext: String },
}

zalo_redact::redacted_debug!(
    enum OpenCheck {
        Open,
        Confirm,
    }
);

/// The "Files" preferences of Settings, kept per installation in `settings.json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilePrefs {
    /// Download files and voice messages under [`Self::auto_download_max_mb`] when they arrive
    /// (`z_file_enable_auto_download`, on by default).
    pub auto_download: bool,
    /// Videos too (Android's "Videos" choice); off by default.
    pub auto_download_videos: bool,
    /// The largest size downloaded ahead, in MiB (one of [`AUTO_DOWNLOAD_SIZES_MB`]).
    pub auto_download_max_mb: u32,
    /// "Save file in folder": where "Save" puts files. `None` is the system's downloads folder.
    pub save_dir: Option<String>,
    /// Extensions the user chose to always open (`z_file_white_list`), lower case, no dot.
    pub trusted_extensions: Vec<String>,
    /// The most the message history on this device takes, in MiB; 0 keeps everything.
    pub history_max_mb: u32,
    /// How long it keeps a message, in days; 0 keeps everything.
    pub history_max_days: u32,
}

/// The limits of the message history, as they are chosen (0 = no limit).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryKeep {
    pub max_mb: u32,
    pub max_days: u32,
}

impl HistoryKeep {
    pub fn keeps_everything(self) -> bool {
        self == Self::default()
    }
}

/// The history on this device and Settings disagree on what to keep: nothing is removed until
/// the user chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryAsk {
    /// The history was kept with these.
    Differs(HistoryKeep),
    /// Its record of them is lost or damaged.
    Unknown,
}

/// The choices of "Message history" (0 = no limit).
pub const HISTORY_SIZES_MB: [u32; 4] = [256, 1024, 4096, 0];
pub const HISTORY_DAYS: [u32; 4] = [30, 365, 1095, 0];

zalo_redact::redacted_debug!(struct FilePrefs { auto_download, auto_download_videos, auto_download_max_mb });

impl Default for FilePrefs {
    fn default() -> Self {
        Self {
            auto_download: true,
            auto_download_videos: false,
            auto_download_max_mb: 30,
            save_dir: None,
            trusted_extensions: Vec::new(),
            // Nothing is removed that the user did not ask to be.
            history_max_mb: 0,
            history_max_days: 0,
        }
    }
}

impl FilePrefs {
    pub fn history_keep(&self) -> HistoryKeep {
        HistoryKeep {
            max_mb: self.history_max_mb,
            max_days: self.history_max_days,
        }
    }

    /// The size limit in bytes.
    pub fn auto_download_max_bytes(&self) -> u64 {
        u64::from(self.auto_download_max_mb) * 1024 * 1024
    }

    /// Whether an incoming attachment is downloaded ahead of time. An unknown size (0) only
    /// counts for pictures and voice messages, which are small.
    pub fn should_auto_download(&self, kind: &AttachmentKind, name: &str, size: u64) -> bool {
        if !self.auto_download || size > self.auto_download_max_bytes() {
            return false;
        }
        match kind {
            AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } | AttachmentKind::Voice => {
                true
            }
            AttachmentKind::Video { .. } => self.auto_download_videos && size > 0,
            AttachmentKind::File => {
                size > 0 && !AUTO_DOWNLOAD_SKIPPED.contains(&extension_of(name).as_str())
            }
        }
    }

    /// What opening the file `name` should do: an extension on the short list or a trusted one
    /// opens; anything else asks, a name without an extension included.
    pub fn open_check(&self, name: &str) -> OpenCheck {
        // Of the name the file gets on disk, not the one the sender wrote.
        let ext = extension_of(&disk_name(name));
        if file_types::is_safe(&ext) || self.is_trusted(&ext) {
            OpenCheck::Open
        } else {
            OpenCheck::Confirm { ext }
        }
    }

    pub fn is_trusted(&self, ext: &str) -> bool {
        self.trusted_extensions.iter().any(|e| e == ext)
    }

    /// "Always open files that have extension ...": remembers `ext` (once).
    pub fn trust(&mut self, ext: &str) {
        let ext = ext.trim().trim_start_matches('.').to_lowercase();
        if !ext.is_empty() && !self.is_trusted(&ext) {
            self.trusted_extensions.push(ext);
        }
    }

    /// Asks again for `ext`.
    pub fn untrust(&mut self, ext: &str) {
        self.trusted_extensions.retain(|e| e != ext);
    }
}

/// Which conversations the clean-up list shows (`STR_RESMGMT_FILTER_*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConvFilter {
    #[default]
    All,
    People,
    Groups,
    Official,
}

/// What kind of conversation some data belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConvKind {
    Person,
    Group,
    Official,
}

impl ConvFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::People, Self::Groups, Self::Official];

    pub fn admits(self, kind: ConvKind) -> bool {
        match self {
            Self::All => true,
            Self::People => kind == ConvKind::Person,
            Self::Groups => kind == ConvKind::Group,
            Self::Official => kind == ConvKind::Official,
        }
    }
}

/// The kinds of downloaded media the clean-up page tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaType {
    /// Pictures and GIFs.
    Photos,
    Videos,
    Files,
    Voice,
}

impl MediaType {
    pub const ALL: [Self; 4] = [Self::Photos, Self::Videos, Self::Files, Self::Voice];
}

impl From<AttachmentKind> for MediaType {
    fn from(kind: AttachmentKind) -> Self {
        match kind {
            AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => Self::Photos,
            AttachmentKind::Video { .. } => Self::Videos,
            AttachmentKind::Voice => Self::Voice,
            AttachmentKind::File => Self::Files,
        }
    }
}

/// The size limits of the "larger than" review list, in MiB; 0 lists everything.
pub const ITEM_SIZES_MB: [u32; 4] = [0, 10, 30, 100];

/// One downloaded file on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItem {
    /// What it was downloaded from; names it in a delete job.
    pub url: String,
    pub conv: ConvId,
    pub media: MediaType,
    /// Its file name on disk.
    pub name: String,
    pub size: u64,
}

/// The disk zalor's data is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
}

impl DiskSpace {
    /// Under 1 GiB or under a twentieth of the disk is left.
    pub fn is_low(self) -> bool {
        self.free < 1024 * 1024 * 1024 || self.free.saturating_mul(20) < self.total
    }
}

/// The downloaded media of one conversation on this computer, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvUsage {
    pub conv: ConvId,
    pub kind: Option<ConvKind>,
    pub photos: u64,
    pub videos: u64,
    pub files: u64,
    pub voice: u64,
}

impl ConvUsage {
    pub fn total(&self) -> u64 {
        self.photos + self.videos + self.files + self.voice
    }

    pub fn bytes(&self, media: MediaType) -> u64 {
        match media {
            MediaType::Photos => self.photos,
            MediaType::Videos => self.videos,
            MediaType::Files => self.files,
            MediaType::Voice => self.voice,
        }
    }
}

/// What a storage scan found, all in bytes. The categories do not overlap and add up to
/// [`Self::total`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageReport {
    /// When the scan finished (ms since the epoch).
    pub at_ms: u64,
    /// Media messages: files kept for opening, downloaded ahead of time, cached pictures.
    pub chat_data: u64,
    /// Files the user saved into their own folder ("Zalo Received Files"). Not deleted by zalor.
    pub saved_files: u64,
    /// Temporary data that makes the app faster and can be cleared.
    pub cache: u64,
    /// The chat cache and what the app needs to run. Never cleared from here.
    pub system: u64,
    /// The message history on this device (docs/history.md), bounded by its limits.
    pub history: u64,
    pub history_ask: Option<HistoryAsk>,
    /// The copies of messages beside the long history: synced from the phone, imported, and
    /// those that could not be applied. No limit removes them.
    pub history_synced: u64,
    /// What of [`Self::history`] holds messages: zero once it is empty, although the record of
    /// what was removed stays.
    pub history_messages: u64,
    /// Data of other accounts that signed in on this computer.
    pub other_accounts: u64,
    /// How many other accounts.
    pub other_account_count: usize,
    /// Per conversation, the largest first.
    pub conversations: Vec<ConvUsage>,
    /// The files those bytes are in, the largest first.
    pub items: Vec<MediaItem>,
    /// `None` where the system does not say.
    pub disk: Option<DiskSpace>,
}

impl StorageReport {
    /// All of zalor's data ("Zalo Data").
    pub fn total(&self) -> u64 {
        self.chat_data
            + self.saved_files
            + self.cache
            + self.system
            + self.history
            + self.other_accounts
    }
}

/// The clean-up page's list: the filter, the search box and the ticked conversations.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CleanupView {
    pub filter: ConvFilter,
    pub query: String,
    selected: Vec<ConvId>,
    /// The media types the user unticked.
    skipped: Vec<MediaType>,
    /// The "larger than" limit of the item list, in MiB.
    pub min_mb: u32,
    /// Ticked items of the item list, by URL.
    ticked: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct CleanupView {}
);

impl CleanupView {
    /// The conversations to list: the filter and the name search applied (`name` maps a
    /// conversation to its name), largest first, those without data left out. Conversations
    /// behind the hidden-chat PIN (`hidden`) are not listed: their names and sizes stay private.
    pub fn visible<'a>(
        &self,
        report: &'a StorageReport,
        name: impl Fn(&ConvId) -> String,
        hidden: impl Fn(&ConvId) -> bool,
    ) -> Vec<&'a ConvUsage> {
        let query = self.query.trim().to_lowercase();
        let mut shown: Vec<&ConvUsage> = report
            .conversations
            .iter()
            .filter(|c| self.bytes_of(c) > 0 && !hidden(&c.conv))
            .filter(|c| self.filter.admits(c.kind.unwrap_or(ConvKind::Person)))
            .filter(|c| query.is_empty() || name(&c.conv).to_lowercase().contains(&query))
            .collect();
        shown.sort_by(|a, b| {
            self.bytes_of(b)
                .cmp(&self.bytes_of(a))
                .then_with(|| a.conv.cmp(&b.conv))
        });
        shown
    }

    pub fn is_selected(&self, conv: &ConvId) -> bool {
        self.selected.contains(conv)
    }

    pub fn toggle(&mut self, conv: &ConvId) {
        if let Some(i) = self.selected.iter().position(|c| c == conv) {
            self.selected.remove(i);
        } else {
            self.selected.push(conv.clone());
        }
    }

    /// Ticks everything in `shown`, or clears the ticks when all of it is ticked already.
    pub fn toggle_all(&mut self, shown: &[&ConvUsage]) {
        if !shown.is_empty() && shown.iter().all(|c| self.is_selected(&c.conv)) {
            self.selected
                .retain(|s| !shown.iter().any(|c| &c.conv == s));
        } else {
            for c in shown {
                if !self.is_selected(&c.conv) {
                    self.selected.push(c.conv.clone());
                }
            }
        }
    }

    pub fn selected(&self) -> &[ConvId] {
        &self.selected
    }

    /// The bytes the ticked conversations hold.
    pub fn selected_bytes(&self, report: &StorageReport) -> u64 {
        report
            .conversations
            .iter()
            .filter(|c| self.is_selected(&c.conv))
            .map(|c| self.bytes_of(c))
            .sum()
    }

    pub fn includes(&self, media: MediaType) -> bool {
        !self.skipped.contains(&media)
    }

    pub fn set_includes(&mut self, media: MediaType, on: bool) {
        self.skipped.retain(|m| *m != media);
        if !on {
            self.skipped.push(media);
        }
    }

    /// The chosen media types.
    pub fn types(&self) -> Vec<MediaType> {
        MediaType::ALL
            .into_iter()
            .filter(|m| self.includes(*m))
            .collect()
    }

    /// What `usage` holds of the chosen types.
    pub fn bytes_of(&self, usage: &ConvUsage) -> u64 {
        self.types().into_iter().map(|m| usage.bytes(m)).sum()
    }

    /// The item list: chosen types, at least `min_mb`, file or chat name matching the search.
    pub fn items<'a>(
        &self,
        report: &'a StorageReport,
        name: impl Fn(&ConvId) -> String,
        hidden: impl Fn(&ConvId) -> bool,
    ) -> Vec<&'a MediaItem> {
        let query = self.query.trim().to_lowercase();
        let min = u64::from(self.min_mb) * 1024 * 1024;
        report
            .items
            .iter()
            .filter(|i| self.includes(i.media) && i.size >= min && !hidden(&i.conv))
            .filter(|i| {
                query.is_empty()
                    || i.name.to_lowercase().contains(&query)
                    || name(&i.conv).to_lowercase().contains(&query)
            })
            .collect()
    }

    pub fn is_ticked(&self, url: &str) -> bool {
        self.ticked.iter().any(|t| t == url)
    }

    pub fn tick(&mut self, url: &str, on: bool) {
        self.ticked.retain(|t| t != url);
        if on {
            self.ticked.push(url.to_owned());
        }
    }

    /// The ticked items that `shown` lists: what a delete covers, so nothing filtered out of
    /// sight is deleted.
    pub fn ticked_in(&self, shown: &[&MediaItem]) -> (Vec<String>, u64) {
        let picked = shown.iter().filter(|i| self.is_ticked(&i.url));
        (
            picked.clone().map(|i| i.url.clone()).collect(),
            picked.map(|i| i.size).sum(),
        )
    }

    /// Forgets ticks of conversations that are gone from `report` (after a clean-up or a rescan).
    pub fn retain_known(&mut self, report: &StorageReport) {
        self.selected.retain(|s| {
            report
                .conversations
                .iter()
                .any(|c| &c.conv == s && c.total() > 0)
        });
        self.ticked
            .retain(|t| report.items.iter().any(|i| &i.url == t));
    }
}

/// "12.3 MB" the way the page prints sizes (powers of 1024, one decimal above a kilobyte).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "a display figure")]
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The accounts whose stored messages an export or a backup is reading (their number), or that
/// are being deleted (`-1`).
static HISTORY_USES: (Mutex<BTreeMap<String, i32>>, Condvar) =
    (Mutex::new(BTreeMap::new()), Condvar::new());

/// Held while the stored messages of one account are read into a copy, or deleted.
#[must_use]
pub struct HistoryUse(String);

fn history_uses() -> MutexGuard<'static, BTreeMap<String, i32>> {
    HISTORY_USES
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// For an export or a backup of `uid`'s messages. Waits while they are being deleted.
pub fn use_history(uid: &str) -> HistoryUse {
    let mut uses = history_uses();
    while uses.get(uid).is_some_and(|n| *n < 0) {
        uses = HISTORY_USES
            .1
            .wait(uses)
            .unwrap_or_else(PoisonError::into_inner);
    }
    *uses.entry(uid.to_owned()).or_default() += 1;
    HistoryUse(uid.to_owned())
}

/// For deleting `uid`'s messages: `None` while a copy of them is being made (it would go out
/// without them), or another deletion runs.
pub fn delete_history_use(uid: &str) -> Option<HistoryUse> {
    let mut uses = history_uses();
    if uses.contains_key(uid) {
        return None;
    }
    uses.insert(uid.to_owned(), -1);
    Some(HistoryUse(uid.to_owned()))
}

impl Drop for HistoryUse {
    fn drop(&mut self) {
        let mut uses = history_uses();
        if let Some(n) = uses.get_mut(&self.0) {
            *n -= 1;
            if *n <= 0 || *n == -2 {
                uses.remove(&self.0);
            }
        }
        HISTORY_USES.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo() -> AttachmentKind {
        AttachmentKind::Image {
            width: 1,
            height: 1,
        }
    }

    #[test]
    fn extensions_are_lower_case_without_the_dot() {
        assert_eq!(extension_of("Report.PDF"), "pdf");
        assert_eq!(extension_of("a.tar.gz"), "gz");
        assert_eq!(extension_of("noext"), "");
        assert_eq!(extension_of(".bashrc"), "");
        assert_eq!(extension_of("dir.d/file"), "");
    }

    #[test]
    fn windows_device_names_are_not_used_as_file_names() {
        for name in ["CON", "nul.txt", "Com1.pdf", "lpt9 .a.b", "aux", "COM¹"] {
            assert_eq!(disk_name(name), format!("_{name}"));
        }
        for name in ["console.txt", "com.pdf", "COM10", "a.con", "null"] {
            assert_eq!(disk_name(name), name);
        }
    }

    #[test]
    fn a_crafted_name_cannot_slip_past_the_open_question() {
        let prefs = FilePrefs::default();
        let long = format!("{}.pdf.exe", "a".repeat(146));
        for name in [
            "evil.exe.",
            "evil.exe . .",
            long.as_str(),
            "x.py",
            "add.xll",
        ] {
            assert!(
                matches!(prefs.open_check(name), OpenCheck::Confirm { .. }),
                "{name}"
            );
        }
        assert_eq!(disk_name("../../evil.exe."), "_.._evil.exe");
        assert_eq!(disk_name("fdp\u{202e}.exe"), "fdp_.exe");
        assert_eq!(system_text("a\u{202e}b\n\u{2067}c"), "ab c");
        assert_eq!(disk_name(&long), format!("{}.exe", "a".repeat(146)));
        assert_eq!(disk_name(" .. "), "download");
        assert_eq!(disk_name(".exe"), "exe");
        // The cut keeps the last extension, the one the question is about.
        let safe = format!("{}.exe.pdf", "a".repeat(146));
        assert!(disk_name(&safe).ends_with("a.pdf"));
        assert_eq!(prefs.open_check(&safe), OpenCheck::Open);
    }

    /// A cut inside a long last extension could leave `.exe`, or `.pdf`, at the end.
    #[test]
    fn a_very_long_extension_does_not_become_another() {
        let prefs = FilePrefs::default();
        for head in [
            "evil.exe",
            "report.pdf",
            &format!("{}.exe", "a".repeat(146)),
        ] {
            let name = disk_name(&format!("{head}{}x", " ".repeat(300)));
            assert_eq!(extension_of(&name), "unknown", "{name}");
            assert!(name.len() <= 200 && name.chars().count() <= 150);
            assert_eq!(disk_name(&name), name);
            assert!(matches!(
                prefs.open_check(&format!("{head}{}x", "y".repeat(300))),
                OpenCheck::Confirm { .. }
            ));
        }
    }

    /// Decomposed (NFD) Vietnamese and joined emoji are cut between letters, not inside one.
    #[test]
    fn a_cut_keeps_a_letter_and_its_marks_together() {
        // "e" with a dot below and a circumflex (ệ), then a family of four.
        for letter in [
            "e\u{323}\u{302}",
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        ] {
            for pad in 0..8 {
                let stem = format!("{}{}", "a".repeat(pad), letter.repeat(100));
                let name = disk_name(&format!("{stem}.exe"));
                let kept = name.strip_suffix(".exe").unwrap();
                assert_eq!((kept.len() - pad) % letter.len(), 0, "{name:?}");
                assert!(name.len() <= 200 && name.chars().count() <= 150);
            }
        }
        // One letter with more marks than a name holds: nothing of it is kept.
        let marks = format!("a{}.exe", "\u{302}".repeat(300));
        assert_eq!(disk_name(&marks), "download.exe");
        // A device name is still within the limits once prefixed.
        let device = disk_name(&format!("con.{}.pdf", "a".repeat(300)));
        assert!(device.starts_with("_con.") && device.chars().count() <= 150);
        assert_eq!(disk_name(&device), device);
    }

    /// File systems limit a name in bytes (255 on Linux and Android), not in characters.
    #[test]
    fn a_long_name_is_cut_by_bytes_and_keeps_its_extension() {
        for stem in ["ệ".repeat(300), "🙂".repeat(100), "a".repeat(300)] {
            let name = disk_name(&format!("{stem}.pdf"));
            assert!(name.len() <= 200, "{} bytes", name.len());
            assert_eq!(extension_of(&name), "pdf", "{name}");
            assert!(stem.starts_with(name.trim_end_matches(".pdf")), "{name}");
            assert_eq!(disk_name(&name), name);
        }
        assert!(disk_name(&"ệ".repeat(300)).len() <= 200);
        // An extension too long to keep is replaced.
        assert!(disk_name(&format!("a.{}", "ệ".repeat(300))).len() <= 200);
    }

    #[test]
    fn the_safe_list_is_sorted_for_the_binary_search() {
        assert!(file_types::SAFE_EXTENSIONS.windows(2).all(|w| w[0] < w[1]));
        assert!(file_types::is_safe("pdf") && file_types::is_safe("docx"));
        assert!(!file_types::is_safe("exe") && !file_types::is_safe("sh"));
    }

    #[test]
    fn auto_download_follows_size_kind_and_type() {
        let mut p = FilePrefs::default();
        assert!(p.should_auto_download(&photo(), "a.jpg", 5_000));
        assert!(
            p.should_auto_download(&photo(), "a.jpg", 0),
            "unknown picture size"
        );
        assert!(p.should_auto_download(&AttachmentKind::Voice, "v.m4a", 0));
        assert!(p.should_auto_download(&AttachmentKind::File, "a.pdf", AUTO_DOWNLOAD_MAX_BYTES));
        assert!(!p.should_auto_download(
            &AttachmentKind::File,
            "a.pdf",
            AUTO_DOWNLOAD_MAX_BYTES + 1
        ));
        assert!(
            !p.should_auto_download(&AttachmentKind::File, "a.pdf", 0),
            "unknown file size"
        );
        assert!(
            !p.should_auto_download(&AttachmentKind::File, "a.ZIP", 10),
            "skipped type"
        );
        assert!(!p.should_auto_download(
            &AttachmentKind::Video {
                width: 1,
                height: 1
            },
            "v",
            0
        ));
        let video = AttachmentKind::Video {
            width: 1,
            height: 1,
        };
        assert!(!p.should_auto_download(&video, "v", 10), "videos are off");
        p.auto_download_videos = true;
        p.auto_download_max_mb = 100;
        assert!(p.should_auto_download(&video, "v", AUTO_DOWNLOAD_MAX_BYTES + 1));
        p.auto_download = false;
        assert!(!p.should_auto_download(&photo(), "a.jpg", 10));
    }

    #[test]
    fn opening_asks_for_unknown_extensions_until_trusted() {
        let mut p = FilePrefs::default();
        assert_eq!(p.open_check("a.pdf"), OpenCheck::Open);
        assert_eq!(
            p.open_check("README"),
            OpenCheck::Confirm { ext: String::new() }
        );
        assert_eq!(
            p.open_check("setup.EXE"),
            OpenCheck::Confirm { ext: "exe".into() }
        );
        p.trust(".EXE");
        p.trust("exe");
        assert_eq!(p.trusted_extensions, ["exe"]);
        assert_eq!(p.open_check("setup.exe"), OpenCheck::Open);
        p.untrust("exe");
        assert!(matches!(
            p.open_check("setup.exe"),
            OpenCheck::Confirm { .. }
        ));
    }

    #[test]
    fn prefs_survive_old_and_new_files() {
        let p: FilePrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p, FilePrefs::default());
        let p: FilePrefs = serde_json::from_str(r#"{"auto_download":false,"future":1}"#).unwrap();
        assert!(!p.auto_download);
    }

    fn usage(id: &str, kind: ConvKind, photos: u64, files: u64) -> ConvUsage {
        ConvUsage {
            conv: ConvId::new(id),
            kind: Some(kind),
            photos,
            files,
            ..ConvUsage::default()
        }
    }

    fn report() -> StorageReport {
        StorageReport {
            conversations: vec![
                usage("u:1", ConvKind::Person, 10, 0),
                usage("g:2", ConvKind::Group, 5, 100),
                usage("u:3", ConvKind::Official, 0, 0),
                usage("u:4", ConvKind::Person, 7, 7),
                usage("g:hide", ConvKind::Group, 9_000, 0),
            ],
            ..StorageReport::default()
        }
    }

    fn names(c: &ConvId) -> String {
        match c.as_str() {
            "u:1" => "An".into(),
            "g:2" => "Team Nam".into(),
            "u:4" => "Nam".into(),
            _ => String::new(),
        }
    }

    #[test]
    fn the_list_is_filtered_searched_and_sorted() {
        // A conversation behind the hidden-chat PIN ("g:hide") is never listed.
        let r = report();
        let mut v = CleanupView::default();
        let ids = |v: &CleanupView| -> Vec<String> {
            v.visible(&r, names, |c| c.as_str() == "g:hide")
                .iter()
                .map(|c| c.conv.as_str().to_owned())
                .collect()
        };
        assert_eq!(
            ids(&v),
            ["g:2", "u:4", "u:1"],
            "empty ones left out, largest first"
        );
        v.filter = ConvFilter::Groups;
        assert_eq!(ids(&v), ["g:2"]);
        v.filter = ConvFilter::All;
        v.query = " nam ".into();
        assert_eq!(ids(&v), ["g:2", "u:4"]);
        v.filter = ConvFilter::Official;
        assert!(ids(&v).is_empty());
    }

    #[test]
    fn ticks_sum_up_and_clear() {
        let r = report();
        let mut v = CleanupView::default();
        let shown = v.visible(&r, names, |c| c.as_str() == "g:hide");
        v.toggle_all(&shown);
        assert_eq!(v.selected().len(), 3);
        assert_eq!(v.selected_bytes(&r), 10 + 105 + 14);
        v.toggle_all(&shown);
        assert!(v.selected().is_empty());
        v.toggle(&ConvId::new("u:1"));
        v.toggle(&ConvId::new("u:1"));
        assert!(v.selected().is_empty());
        v.toggle(&ConvId::new("gone"));
        v.retain_known(&r);
        assert!(v.selected().is_empty());
    }

    #[test]
    fn types_and_sizes_narrow_the_clean_up() {
        let mut r = report();
        let item = |url: &str, media, size| MediaItem {
            url: url.into(),
            conv: ConvId::new("u:4"),
            media,
            name: url.into(),
            size,
        };
        r.items = vec![
            item("big.pdf", MediaType::Files, 40 * 1024 * 1024),
            item("a.jpg", MediaType::Photos, 7),
        ];
        let mut v = CleanupView::default();
        v.set_includes(MediaType::Photos, false);
        let shown = v.visible(&r, names, |_| false);
        assert_eq!(shown.len(), 2, "only chats with files are left");
        assert_eq!(v.bytes_of(shown[0]), 100);
        v.set_includes(MediaType::Photos, true);
        v.min_mb = 30;
        let items = v.items(&r, names, |_| false);
        assert_eq!(items.len(), 1);
        v.tick("big.pdf", true);
        v.tick("a.jpg", true);
        let (urls, bytes) = v.ticked_in(&items);
        assert_eq!(urls, ["big.pdf"], "a hidden tick is not deleted");
        assert_eq!(bytes, 40 * 1024 * 1024);
        assert!(
            DiskSpace {
                free: 5,
                total: 100
            }
            .is_low()
        );
        assert!(
            !DiskSpace {
                free: 50 << 30,
                total: 100 << 30
            }
            .is_low()
        );
    }

    #[test]
    fn sizes_print_in_binary_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(30 * 1024 * 1024), "30.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn the_report_adds_up() {
        let r = StorageReport {
            chat_data: 1,
            saved_files: 2,
            cache: 4,
            system: 8,
            other_accounts: 16,
            ..StorageReport::default()
        };
        assert_eq!(r.total(), 31);
    }

    #[test]
    fn a_name_cannot_hide_its_ending() {
        let p = FilePrefs::default();
        for name in [
            "photo\u{202e}gpj.exe",
            "photo.jpg.exe",
            "photo.jpg      .exe",
            "tool.exe. . .",
            "tool.exe   ",
            "photo.jpg\u{200b}",
            "photo\u{ff0e}jpg",
            "noextension",
        ] {
            assert!(
                matches!(p.open_check(name), OpenCheck::Confirm { .. }),
                "{name:?}"
            );
        }
        assert_eq!(shown_name("a.jpg \u{2800}\u{2800}   .exe"), "a.jpg __ .exe");
        assert_eq!(shown_name("a\u{202e}b.exe"), "a_b.exe");
    }
}
