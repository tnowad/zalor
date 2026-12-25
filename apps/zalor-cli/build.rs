//! Writes the man pages and shell completions of `zalor` next to the binaries, in
//! `target/<profile>/share` (packaging/linux/install-files.sh installs them from there).

use std::path::PathBuf;

use clap::CommandFactory as _;
use clap_complete::Shell;

#[path = "src/cli.rs"]
#[allow(dead_code)] // the script reads the definitions and builds nothing from them
mod cli;

fn main() -> std::io::Result<()> {
    println!("cargo::rerun-if-changed=src/cli.rs");
    println!("cargo::rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    // OUT_DIR is somewhere below `<target>/<profile>/build`; how deep depends on the Cargo.
    let profile = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(std::path::Path::parent);
    let share = profile.unwrap_or(&out).join("share");
    let man = share.join("man/man1");
    let completions = share.join("completions");
    std::fs::create_dir_all(&man)?;
    std::fs::create_dir_all(&completions)?;
    let mut command = cli::Cli::command();
    clap_mangen::generate_to(command.clone(), &man)?;
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::PowerShell] {
        clap_complete::generate_to(shell, &mut command, "zalor", &completions)?;
    }
    Ok(())
}
