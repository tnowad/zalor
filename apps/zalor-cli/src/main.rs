use std::path::PathBuf;

use anyhow::Context as _;
use clap::{Args, Parser, Subcommand};

mod account;
mod act;
mod chat;
mod contacts;
mod exit;
mod icons;
mod labels;
mod login;
mod qr;
mod rowstate;
mod sync;
mod table;
mod tail;

#[derive(Parser)]
#[command(name = "zalor", version, about = "Native Zalo client — CLI tools")]
struct Cli {
    /// Run as this remembered account (see `zalor accounts`) instead of the active one, which
    /// stays the active one
    #[arg(long, global = true, value_name = "UID")]
    account: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Log in by scanning a QR code with the Zalo app, and save the session
    Login(LoginArgs),
    /// Delete the stored session (local only; the server session is not revoked)
    Logout(LogoutArgs),
    /// Show the stored session's account id and age (no network)
    Whoami,
    /// List the accounts remembered on this computer (no network)
    Accounts,
    /// Show your own profile
    Me(chat::OutputArgs),
    /// List your friends
    Friends(chat::OutputArgs),
    /// Read-only check of the contacts calls: friend requests, blocked list, birthdays (counts
    /// and key names only)
    Contacts(contacts::ContactsArgs),
    /// Read-only check of the row menu's account-side state: mutes, hidden-chat PIN status,
    /// nicknames, group invitations (counts and key names only)
    Rowstate,
    /// List the groups you are in
    Groups(chat::OutputArgs),
    /// List your conversation labels ("Phân loại"), read-only
    Labels(chat::OutputArgs),
    /// List conversations (groups and recent 1-1 threads) by last activity
    Chats(chat::ChatsArgs),
    /// Show the newest messages of a group, or of a 1-1 chat synced with `zalor sync`
    History(chat::HistoryArgs),
    /// Send a text message to a user (1-1; unverified call) or a group
    Send(act::SendArgs),
    /// Show "typing..." to a user (unverified call) or a group
    Typing(act::TypingArgs),
    /// Mark the newest messages of a 1-1 chat read (read receipts; unverified call). Uses the
    /// messages synced by `zalor sync`
    Read(act::ReadArgs),
    /// React to a message (unverified call). The message type comes from the stored message
    React(act::ReactArgs),
    /// Recall (undo) one of your messages (unverified call)
    Recall(act::RecallArgs),
    /// Copy the message history from your phone (Zalo's "sync messages"), including 1-1 chats,
    /// into the local history store. You confirm on the phone; no QR code is needed. Takes over
    /// the realtime connection of an open Zalo Web/PC session
    Sync(sync::SyncArgs),
    /// Follow realtime events (messages, receipts, controls), one line each.
    /// Takes over the realtime connection of an open Zalo Web/PC session
    Tail(tail::TailArgs),
    /// Use the icons of your own Zalo PC in the app (nothing is bundled with zalor)
    #[command(subcommand)]
    Icons(icons::IconsCmd),
    /// Work with Zalo PC backup files
    #[command(subcommand)]
    Backup(BackupCmd),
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
    /// with no other account remembered, the new login replaces the stored one.
    #[arg(long)]
    pub add: bool,
    /// `zpw_type` / `type` sent to Zalo (23 macOS, 24 Windows, 25 Linux, 30 web).
    /// Defaults to what Zalo PC sends on this OS.
    #[arg(long, value_name = "N", default_value_t = zalo_client::http::native_zpw_type())]
    pub zpw_type: u32,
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
enum BackupCmd {
    /// Decrypt a Zalo PC backup and extract its databases
    Decrypt {
        /// Encrypted backup file
        input: PathBuf,
        /// Directory to write the extracted files into
        out_dir: PathBuf,
        /// Backup private key (prefer the env var to keep it out of shell history)
        #[arg(long, env = "ZALOR_BACKUP_KEY", hide_env_values = true)]
        key: String,
    },
}

fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => exit::report(&e),
    }
}

fn run() -> anyhow::Result<()> {
    // Quiet by default; `RUST_LOG=zalo_client=debug` shows the sync steps.
    zalo_redact::install_panic_hook();
    let mut logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"));
    // Libraries that log payloads stay at warn unless `RUST_LOG` names them.
    let named = std::env::var("RUST_LOG").unwrap_or_default();
    for target in zalo_redact::QUIET_TARGETS {
        if !named.contains(target) {
            logger.filter_module(target, log::LevelFilter::Warn);
        }
    }
    logger.init();
    zalo_client::install_crypto_provider();
    let cli = Cli::parse();
    if cli.account.is_some() && matches!(cli.command, Command::Login(_)) {
        anyhow::bail!("`login` signs in whoever scans the code: use `login --add`, not --account");
    }
    account::select(cli.account);
    match cli.command {
        Command::Login(args) => runtime()?.block_on(login::run(&args))?,
        Command::Logout(args) => account::logout(args.remove)?,
        Command::Whoami => account::whoami()?,
        Command::Accounts => account::list()?,
        Command::Me(out) => runtime()?.block_on(chat::me(&chat::Ctx::open()?, &out))?,
        Command::Friends(out) => runtime()?.block_on(chat::friends(&chat::Ctx::open()?, &out))?,
        Command::Contacts(args) => {
            runtime()?.block_on(contacts::run(&chat::Ctx::open()?, &args))?;
        }
        Command::Rowstate => runtime()?.block_on(rowstate::run(&chat::Ctx::open()?))?,
        Command::Groups(out) => runtime()?.block_on(chat::groups(&chat::Ctx::open()?, &out))?,
        Command::Labels(out) => runtime()?.block_on(labels::run(&chat::Ctx::open()?, &out))?,
        Command::Chats(args) => runtime()?.block_on(chat::chats(&chat::Ctx::open()?, &args))?,
        Command::History(args) => {
            runtime()?.block_on(chat::history(&chat::Ctx::open()?, &args))?;
        }
        Command::Send(args) => runtime()?.block_on(act::send(&chat::Ctx::open()?, &args))?,
        Command::Typing(args) => runtime()?.block_on(act::typing(&chat::Ctx::open()?, &args))?,
        Command::Read(args) => runtime()?.block_on(act::read(&chat::Ctx::open()?, &args))?,
        Command::React(args) => runtime()?.block_on(act::react(&chat::Ctx::open()?, &args))?,
        Command::Recall(args) => runtime()?.block_on(act::recall(&chat::Ctx::open()?, &args))?,
        Command::Tail(args) => runtime()?.block_on(tail::run(&chat::Ctx::open()?, &args))?,
        Command::Sync(args) => runtime()?.block_on(sync::run(&chat::Ctx::open()?, &args))?,
        Command::Icons(cmd) => icons::run(&cmd)?,
        Command::Backup(BackupCmd::Decrypt {
            input,
            out_dir,
            key,
        }) => {
            let files = zalo_backup::decrypt_to_dir(&input, &out_dir, &key, |name| {
                println!("extracted {name}");
            })
            .with_context(|| format!("decrypting {}", input.display()))?;
            println!("{} file(s) written to {}", files.len(), out_dir.display());
        }
    }
    Ok(())
}
