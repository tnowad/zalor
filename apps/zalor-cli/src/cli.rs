//! The command line of `zalor`. Only clap and the standard library here: the build script
//! includes this file too, to write the man pages and the shell completions.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Exit codes that scripts can rely on, shown in `zalor --help` and the man page.
pub const EXIT_HELP: &str = "Exit codes:
  0  done
  1  failed
  2  wrong arguments
  3  the session expired: run `zalor login`
  4  not logged in
  5  nothing matched, or no such chat
  6  nothing on this device to answer from; `--online` would ask Zalo
  7  a hidden chat: its PIN is needed, or which chats are hidden is not known
  130  cancelled";

#[derive(Parser)]
#[command(
    name = "zalor",
    version,
    about = "Native Zalo client — CLI tools",
    after_help = EXIT_HELP
)]
pub struct Cli {
    /// Run as this remembered account (see `zalor accounts`) instead of the active one, which
    /// stays the active one. With `tail` or `sync` beside the running app, two accounts are
    /// connected at once, both with this computer's one device ID
    #[arg(long, global = true, value_name = "UID")]
    pub account: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Log in by scanning a QR code with the Zalo app, and save the session
    Login(LoginArgs),
    /// Delete the stored session (local only; the server session is not revoked)
    Logout(LogoutArgs),
    /// Show the stored session's account id and age (no network)
    Whoami,
    /// List the accounts remembered on this computer (no network)
    Accounts,
    /// The running app's unread count for Waybar, Polybar, i3blocks and scripts, from the
    /// session bus (Linux, no network; docs/bars.md)
    Bar(BarArgs),
    /// Show your own profile (connects to Zalo)
    Me(OutputArgs),
    /// List your friends (connects to Zalo)
    Friends(OutputArgs),
    /// Read-only check of the contacts calls: friend requests, blocked list, birthdays (counts
    /// and key names only)
    Contacts(ContactsArgs),
    /// Read-only check of the row menu's account-side state: mutes, hidden-chat PIN status,
    /// nicknames, group invitations (counts and key names only)
    Rowstate,
    /// List the groups you are in (connects to Zalo)
    Groups(OutputArgs),
    /// List your conversation labels ("Phân loại"), read-only (connects to Zalo)
    Labels(OutputArgs),
    /// List conversations by last activity, from this device; `--online` asks Zalo
    Chats(ChatsArgs),
    /// Show the newest messages of a chat, from this device; `--online` asks Zalo for a
    /// group's
    History(HistoryArgs),
    /// Search the messages on this device
    Search(SearchArgs),
    /// Write chats to a folder or a zip file as HTML, text and JSON (docs/export.md)
    Export(ExportArgs),
    /// Send a text message to a user (1-1; unverified call) or a group
    Send(SendArgs),
    /// Show "typing..." to a user (unverified call) or a group
    Typing(TypingArgs),
    /// Mark the newest messages of a 1-1 chat read (read receipts; unverified call). Uses the
    /// messages synced by `zalor sync`
    Read(ReadArgs),
    /// React to a message (unverified call). The message type comes from the stored message
    React(ReactArgs),
    /// Recall (undo) one of your messages (unverified call)
    Recall(RecallArgs),
    /// Copy the message history from your phone (Zalo's "sync messages"), including 1-1 chats,
    /// into the local history store. You confirm on the phone; no QR code is needed. Takes over
    /// the realtime connection of an open Zalo Web/PC session
    Sync(SyncArgs),
    /// Follow realtime events (messages, receipts, controls), one line each.
    /// Takes over the realtime connection of an open Zalo Web/PC session
    Tail(TailArgs),
    /// Use the icons of your own Zalo PC in the app (nothing is bundled with zalor)
    #[command(subcommand)]
    Icons(IconsCmd),
    /// Work with Zalo PC backup files
    #[command(subcommand)]
    Backup(BackupCmd),
}

#[derive(Args)]
pub struct BarArgs {
    /// How each line is written
    #[arg(long, value_enum, default_value_t = BarFormat::Text)]
    pub format: BarFormat,
    /// Keep running and write a line at each change, also across restarts of the app
    #[arg(long)]
    pub follow: bool,
    /// Show or hide the app's window instead of writing anything
    #[arg(long, conflicts_with_all = ["format", "follow", "hide_zero", "prefix"])]
    pub toggle: bool,
    /// Write an empty text when nothing is unread
    #[arg(long)]
    pub hide_zero: bool,
    /// Put this before the count; left out whenever the text is empty
    #[arg(long, value_name = "TEXT")]
    pub prefix: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BarFormat {
    /// The count alone; an empty line when the app is not running or signed out
    Text,
    /// A Waybar custom module's JSON, with `return-type: json`
    Waybar,
    /// A Polybar script's line
    Polybar,
    /// An i3blocks block, with `format=json`; with `--follow`, a left click shows or hides
    I3blocks,
    /// Every field as JSON, for other programs
    Json,
}

#[derive(Args)]
pub struct LogoutArgs {
    /// Also delete everything else of the account on this computer, as the app's "Remove from
    /// this device" does (docs/accounts.md). Encrypted-chat keys and files you saved stay.
    #[arg(long)]
    pub remove: bool,
}

#[derive(Args)]
#[expect(clippy::struct_excessive_bools, reason = "independent flags")]
pub struct LoginArgs {
    /// Keep the account that is signed in and add another (docs/accounts.md). Without it, and
    /// with no other account remembered, the new login replaces the stored one. Asks first.
    #[arg(long)]
    pub add: bool,
    /// Answer the question of `--add` with yes, for a script.
    #[arg(long, requires = "add")]
    pub yes: bool,
    /// `zpw_type` / `type` sent to Zalo (23 macOS, 24 Windows, 25 Linux, 30 web).
    /// Defaults to what Zalo PC sends on this OS.
    #[arg(long, value_name = "N")]
    pub zpw_type: Option<u32>,
    /// User agent to present instead of Zalo PC's own
    /// `ZaloPC-<platform>-<zpw_type>v<zpw_ver>` (e.g. `ZaloPC-linux-25v698`).
    /// The device id embeds md5(user agent), so a new one is generated (and,
    /// unless --dry-run, saved) whenever the user agent differs from the
    /// stored device's.
    #[arg(long, value_name = "UA")]
    pub user_agent: Option<String>,
    /// Ask the server for the QR payload (`self_g=1`) instead of a PNG.
    #[arg(long)]
    pub qr_payload: bool,
    /// Draw the QR for a light terminal background (dark modules as blocks).
    #[arg(long)]
    pub light_terminal: bool,
    /// Print the first request(s) that would be sent, with secrets redacted,
    /// and exit without touching the network or saving anything.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Subcommand)]
pub enum BackupCmd {
    /// Decrypt a Zalo PC backup and extract its databases
    Decrypt {
        /// Encrypted backup file
        input: PathBuf,
        /// Directory to write the extracted files into
        out_dir: PathBuf,
        /// Backup private key. Asked for when none is given. On the command line it can be
        /// read by other programs: prefer --key-file, --ask-key or the variable
        #[arg(long, env = "ZALOR_BACKUP_KEY", hide_env_values = true)]
        key: Option<String>,
        /// Read the key from this file; `-` is standard input
        #[arg(long, value_name = "PATH", conflicts_with = "ask_key")]
        key_file: Option<PathBuf>,
        /// Ask for the key on the terminal, without showing it
        #[arg(long)]
        ask_key: bool,
    },
}

/// How a command that reads may get its data.
#[derive(Args, Default)]
pub struct AccessArgs {
    /// Connect to Zalo. Without it only what is on this device is read and nothing connects
    #[arg(long)]
    pub online: bool,
    /// PIN of hidden chats, to include them (checked with `--online`, which fetches its hash)
    #[arg(
        long,
        value_name = "PIN",
        env = "ZALOR_HIDDEN_PIN",
        hide_env_values = true
    )]
    pub hidden_pin: Option<String>,
}

#[derive(Args)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct ChatsArgs {
    /// Show at most N conversations
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Only chats with unread messages
    #[arg(long)]
    pub unread: bool,
    /// Only groups
    #[arg(long, conflicts_with = "users")]
    pub groups: bool,
    /// Only 1-1 chats
    #[arg(long)]
    pub users: bool,
    /// Only chats whose name contains TEXT (case is ignored)
    #[arg(long, value_name = "TEXT")]
    pub name: Option<String>,
    /// With `--online`: list chats with strangers one by one instead of one "Strangers" row
    #[arg(long, requires = "online")]
    pub expand_strangers: bool,
    #[command(flatten)]
    pub access: AccessArgs,
    #[command(flatten)]
    pub out: OutputArgs,
}

/// A span of days.
#[derive(Args, Default)]
pub struct RangeArgs {
    /// Messages from this day on (YYYY-MM-DD, local time)
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,
    /// Messages up to and including this day
    #[arg(long, value_name = "DATE")]
    pub until: Option<String>,
}

#[derive(Args)]
pub struct HistoryArgs {
    /// Group id (see `zalor groups`)
    #[arg(
        long,
        value_name = "ID",
        required_unless_present = "user",
        conflicts_with = "user"
    )]
    pub group: Option<String>,
    /// User id of a 1-1 chat
    #[arg(long, value_name = "ID")]
    pub user: Option<String>,
    /// Number of newest messages to show
    #[arg(long, value_name = "N", default_value_t = 50,
          value_parser = clap::value_parser!(u32).range(1..=100_000))]
    pub limit: u32,
    /// Show what is older than this message id
    #[arg(long, value_name = "MSG_ID")]
    pub before: Option<String>,
    /// Only messages that contain TEXT
    #[arg(long, value_name = "TEXT")]
    pub contains: Option<String>,
    /// Only messages sent by this user id
    #[arg(long, value_name = "ID")]
    pub sender: Option<String>,
    #[command(flatten)]
    pub range: RangeArgs,
    #[command(flatten)]
    pub access: AccessArgs,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct SearchArgs {
    /// Words to look for (case and accents are ignored)
    #[arg(required = true, num_args = 1.., value_name = "TEXT")]
    pub query: Vec<String>,
    /// Only this 1-1 chat
    #[arg(long, value_name = "ID")]
    pub user: Option<String>,
    /// Only this group
    #[arg(long, value_name = "ID", conflicts_with = "user")]
    pub group: Option<String>,
    /// Show at most N messages, newest first
    #[arg(long, value_name = "N", default_value_t = 100)]
    pub limit: usize,
    #[command(flatten)]
    pub range: RangeArgs,
    #[command(flatten)]
    pub access: AccessArgs,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Html,
    Text,
    Json,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Language {
    En,
    Vi,
}

#[derive(Args)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct ExportArgs {
    /// A 1-1 chat to export (may be repeated)
    #[arg(long, value_name = "ID", required_unless_present_any = ["group", "all"])]
    pub user: Vec<String>,
    /// A group to export (may be repeated)
    #[arg(long, value_name = "ID")]
    pub group: Vec<String>,
    /// Every chat on this device (hidden ones only with their PIN)
    #[arg(long, conflicts_with_all = ["user", "group"])]
    pub all: bool,
    /// The folder to write, which must be new or empty; a name ending in .zip makes a zip file
    #[arg(short, long, value_name = "PATH")]
    pub output: PathBuf,
    /// Encrypt the zip file (AES-256, for 7-Zip or WinZip). The file names inside stay
    /// visible; they are numbers, not chat or file names. On the command line it can be read
    /// by other programs: prefer --password-file, --ask-password or the variable
    #[allow(clippy::doc_markdown)] // shown in --help as it is
    #[arg(
        long,
        value_name = "PASSWORD",
        env = "ZALOR_EXPORT_PASSWORD",
        hide_env_values = true
    )]
    pub password: Option<String>,
    /// Encrypt with the password in this file; `-` is standard input
    #[arg(long, value_name = "PATH", conflicts_with = "ask_password")]
    pub password_file: Option<PathBuf>,
    /// Encrypt with a password asked for on the terminal (twice), without showing it
    #[arg(long)]
    pub ask_password: bool,
    /// What to write (all three by default)
    #[arg(long, value_enum, value_delimiter = ',')]
    pub format: Vec<Format>,
    /// Leave photos and stickers out
    #[arg(long)]
    pub no_pictures: bool,
    /// Leave videos out
    #[arg(long)]
    pub no_videos: bool,
    /// Leave voice messages out
    #[arg(long)]
    pub no_voice: bool,
    /// Leave files out
    #[arg(long)]
    pub no_files: bool,
    /// Initials instead of names
    #[arg(long)]
    pub initials: bool,
    /// First download the voice messages and files that are missing, one a second, up to the
    /// automatic download size limit (needs `--online`)
    #[arg(long, requires = "online")]
    pub download: bool,
    /// Language of the export (the system's by default)
    #[arg(long, value_enum)]
    pub lang: Option<Language>,
    #[command(flatten)]
    pub range: RangeArgs,
    #[command(flatten)]
    pub access: AccessArgs,
}

/// The chat a command acts on.
#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct ThreadArgs {
    /// User id (a 1-1 chat; see `zalor friends`)
    #[arg(long, value_name = "ID")]
    pub user: Option<String>,
    /// Group id (see `zalor groups`)
    #[arg(long, value_name = "ID")]
    pub group: Option<String>,
}

#[derive(Args)]
pub struct SendArgs {
    #[command(flatten)]
    pub to: ThreadArgs,
    /// Message text (several words are joined with spaces)
    #[arg(required = true, num_args = 1.., value_name = "TEXT")]
    pub text: Vec<String>,
    /// Send even when the chat's disappearing-message time cannot be read: the message then
    /// has no time limit
    #[arg(long)]
    pub without_timer_check: bool,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct TypingArgs {
    #[command(flatten)]
    pub to: ThreadArgs,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct ReadArgs {
    /// User id of the 1-1 chat to mark read
    #[arg(long, value_name = "ID")]
    pub user: String,
    /// How many of the peer's newest synced messages to mark read
    #[arg(long, value_name = "N", default_value_t = 20,
          value_parser = clap::value_parser!(u32).range(1..=500))]
    pub limit: u32,
    #[command(flatten)]
    pub out: OutputArgs,
}

/// Where a command finds the message it acts on, and overrides for one that is not stored.
#[derive(Args)]
pub struct MsgArgs {
    #[command(flatten)]
    pub to: ThreadArgs,
    /// The message's server id (`msgId`; `zalor history` with `--json`, or what `zalor send`
    /// printed)
    #[arg(long = "msg", value_name = "MSG_ID")]
    pub msg_id: String,
    /// The message's client id (`cliMsgId`), for a message that is not in the synced copy or
    /// the group's recent history (e.g. one just sent: `zalor send` prints it)
    #[arg(long, value_name = "ID")]
    pub cli_msg_id: Option<u64>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ReactIcon {
    /// `/-strong` (rType 3)
    Like,
    /// `/-heart` (rType 5)
    Heart,
    /// `:>` (rType 0)
    Haha,
    /// `:o` (rType 32)
    Wow,
    /// `:-((` (rType 2)
    Cry,
    /// `:-h` (rType 20)
    Angry,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum TargetType {
    Text,
    Photo,
    Sticker,
    File,
}

#[derive(Args)]
pub struct ReactArgs {
    #[command(flatten)]
    pub msg: MsgArgs,
    /// The reaction
    #[arg(long, value_enum, default_value = "like")]
    pub icon: ReactIcon,
    /// The target's type, for a message that is not stored (else taken from the message)
    #[arg(long = "type", value_enum, value_name = "TYPE")]
    pub kind: Option<TargetType>,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct RecallArgs {
    #[command(flatten)]
    pub msg: MsgArgs,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct ContactsArgs {
    /// Also look up this phone number with `friend/profile/get` (your own, to confirm the shape)
    #[arg(long, value_name = "PHONE")]
    pub phone: Option<String>,
    /// Look up your own number (read from your profile, never printed)
    #[arg(long, conflicts_with = "phone")]
    pub own: bool,
}

#[derive(Args)]
pub struct TailArgs {
    /// Print every event as one JSON object per line (`{"event": .., ...raw}`)
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct SyncArgs {
    /// Ask for the last N days of history
    #[arg(long, value_name = "N", default_value_t = 30, conflicts_with = "all")]
    pub days: u32,
    /// Ask for all the history the phone has
    #[arg(long)]
    pub all: bool,
    /// Only the conversation list, no messages
    #[arg(long)]
    pub conversations_only: bool,
    /// Seconds to wait for you to confirm on the phone
    #[arg(long, value_name = "SECS", default_value_t = 120)]
    pub confirm_timeout: u64,
    /// Seconds to wait between two batches from the phone
    #[arg(long, value_name = "SECS", default_value_t = 30)]
    pub batch_timeout: u64,
}

#[derive(Subcommand)]
pub enum IconsCmd {
    /// Copy the icons of a local Zalo PC install (or unpacked bundle) into zalor's data
    /// directory. The app draws them on its next start; delete that directory to undo
    Extract(ExtractArgs),
}

#[derive(Args)]
pub struct ExtractArgs {
    /// The install or bundle: the directory holding `pc-dist`, or `pc-dist` itself
    pub source: PathBuf,
    /// Write here instead of `<zalor data directory>/zalo-icons`
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
}

#[derive(Args, Default)]
pub struct OutputArgs {
    /// Print JSON instead of a table
    #[arg(long)]
    pub json: bool,
}
