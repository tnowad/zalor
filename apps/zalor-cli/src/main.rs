use anyhow::Context as _;
use clap::{CommandFactory as _, FromArgMatches as _};
use cli::{BackupCmd, Cli, Command};

mod account;
mod act;
mod bar;
mod chat;
mod cli;
mod contacts;
mod exit;
mod export;
mod icons;
mod labels;
mod local;
mod login;
mod qr;
mod read;
mod rowstate;
mod secret;
mod sync;
mod table;
mod tail;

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
    let matches = Cli::command().get_matches();
    secret::warn_exposed(&matches);
    let cli = Cli::from_arg_matches(&matches)?;
    if cli.account.is_some() && matches!(cli.command, Command::Login(_)) {
        anyhow::bail!("`login` signs in whoever scans the code: use `login --add`, not --account");
    }
    account::select(cli.account);
    match cli.command {
        Command::Login(args) => runtime()?.block_on(login::run(&args))?,
        Command::Logout(args) => account::logout(args.remove)?,
        Command::Whoami => account::whoami()?,
        Command::Accounts => account::list()?,
        Command::Bar(args) => bar::run(&args)?,
        Command::Me(out) => runtime()?.block_on(chat::me(&chat::Ctx::open()?, &out))?,
        Command::Friends(out) => runtime()?.block_on(chat::friends(&chat::Ctx::open()?, &out))?,
        Command::Contacts(args) => {
            runtime()?.block_on(contacts::run(&chat::Ctx::open()?, &args))?;
        }
        Command::Rowstate => runtime()?.block_on(rowstate::run(&chat::Ctx::open()?))?,
        Command::Groups(out) => runtime()?.block_on(chat::groups(&chat::Ctx::open()?, &out))?,
        Command::Labels(out) => runtime()?.block_on(labels::run(&chat::Ctx::open()?, &out))?,
        Command::Chats(args) => read::chats(&args)?,
        Command::History(args) => read::history(&args)?,
        Command::Search(args) => read::search(&args)?,
        Command::Export(args) => export::run(&args)?,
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
            key_file,
            ask_key,
        }) => {
            let key = secret::backup_key(key, key_file.as_deref(), ask_key)?;
            let files = zalo_backup::decrypt_to_dir(&input, &out_dir, &key, |name| {
                println!("extracted {name}");
            })
            .with_context(|| format!("decrypting {}", input.display()))?;
            println!("{} file(s) written to {}", files.len(), out_dir.display());
        }
    }
    Ok(())
}
