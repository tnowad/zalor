//! Data and storage management, the pure part: the "Files" preferences (auto-download, the folder
//! files are saved in, the extensions that open without asking), the figures a storage scan
//! reports, and the conversation list of the "review and clean up" page.
//!
//! Behaviour and defaults follow the Zalo PC 26.12.10 bundle; `docs/re/storage-management.md` lists
//! every rule with where it was read. Scanning and deleting are the app's (`apps/zalor/src/storage.rs`);
//! this module has no I/O.

use serde::{Deserialize, Serialize};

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
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The file name a received file is saved and opened under. A sender picks `name`, so it must
/// stay one path component and mean the same to the file system as to [`extension_of`]:
/// separators, reserved and bidirectional-override characters are replaced, leading and
/// trailing dots and spaces dropped (Windows drops trailing ones, turning `a.exe.` into
/// `a.exe`), and the length capped.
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
    let capped: String = cleaned.trim_matches(edge).chars().take(150).collect();
    // The cap can leave a dot or a space at the end again.
    let capped = capped.trim_end_matches(edge);
    if capped.is_empty() {
        "download".to_owned()
    } else {
        capped.to_owned()
    }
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
}

zalo_redact::redacted_debug!(struct FilePrefs { auto_download, auto_download_videos, auto_download_max_mb });

impl Default for FilePrefs {
    fn default() -> Self {
        Self {
            auto_download: true,
            auto_download_videos: false,
            auto_download_max_mb: 30,
            save_dir: None,
            trusted_extensions: Vec::new(),
        }
    }
}

impl FilePrefs {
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

    /// What opening the file `name` should do: no extension, a safe one or a trusted one opens;
    /// anything else asks.
    pub fn open_check(&self, name: &str) -> OpenCheck {
        // Of the name the file gets on disk, not the one the sender wrote.
        let ext = extension_of(&disk_name(name));
        if ext.is_empty() || file_types::is_safe(&ext) || self.is_trusted(&ext) {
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
    /// Chat history and what the app needs to run. Never cleared from here.
    pub system: u64,
    /// Data of other accounts that signed in on this computer.
    pub other_accounts: u64,
    /// How many other accounts.
    pub other_account_count: usize,
    /// Per conversation, the largest first.
    pub conversations: Vec<ConvUsage>,
}

impl StorageReport {
    /// All of zalor's data ("Zalo Data").
    pub fn total(&self) -> u64 {
        self.chat_data + self.saved_files + self.cache + self.system + self.other_accounts
    }
}

/// The clean-up page's list: the filter, the search box and the ticked conversations.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CleanupView {
    pub filter: ConvFilter,
    pub query: String,
    selected: Vec<ConvId>,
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
            .filter(|c| c.total() > 0 && !hidden(&c.conv))
            .filter(|c| self.filter.admits(c.kind.unwrap_or(ConvKind::Person)))
            .filter(|c| query.is_empty() || name(&c.conv).to_lowercase().contains(&query))
            .collect();
        shown.sort_by(|a, b| b.total().cmp(&a.total()).then_with(|| a.conv.cmp(&b.conv)));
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
            .map(ConvUsage::total)
            .sum()
    }

    /// Forgets ticks of conversations that are gone from `report` (after a clean-up or a rescan).
    pub fn retain_known(&mut self, report: &StorageReport) {
        self.selected.retain(|s| {
            report
                .conversations
                .iter()
                .any(|c| &c.conv == s && c.total() > 0)
        });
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
    fn a_crafted_name_cannot_slip_past_the_open_question() {
        let prefs = FilePrefs::default();
        let long = format!("{}.exe.pdf", "a".repeat(146));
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
        assert_eq!(disk_name(&long), format!("{}.exe", "a".repeat(146)));
        assert_eq!(disk_name(" .. "), "download");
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
        assert_eq!(p.open_check("README"), OpenCheck::Open);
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
}
