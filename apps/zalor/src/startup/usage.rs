//! `--help` and `--version`, which print and leave without starting anything.

/// The options of `zalor-desktop`, also in its man page and shell completions
/// (`packaging/linux`).
const HELP: &str = "Usage: zalor-desktop [OPTION]... [FILE|LINK]...

Unofficial native Zalo client. Files open a \"Send to...\" picker; zalo: and
https://zalo.me/ links open the matching dialog. Nothing is sent or looked up
until you confirm it.

  --minimized     start in the tray
  --new-message   start a new message
  --toggle-mute   silence notifications for an hour, or lift that
  --quit          quit the running zalor
  --safe-mode     use a software renderer and the default window placement
  --fake          run on made-up data, without an account
  --help          show this help
  --version       show the version";

/// The text to print for `args`, if they ask for one.
pub fn answer(args: impl Iterator<Item = String>) -> Option<String> {
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" => return Some(HELP.to_owned()),
            "--version" | "-V" => {
                return Some(format!("zalor-desktop {}", env!("CARGO_PKG_VERSION")));
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The man page and the three completion files name every option of the help.
    #[test]
    fn the_packaged_files_name_every_option() {
        let linux = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux");
        let options: Vec<&str> = HELP
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .filter(|w| w.starts_with("--"))
            .collect();
        assert_eq!(options.len(), 8);
        for (file, prefix) in [
            ("man/zalor-desktop.1", r"\-\-"),
            ("completions/zalor-desktop.bash", "--"),
            ("completions/_zalor-desktop", "--"),
            ("completions/zalor-desktop.fish", "-l "),
        ] {
            let text = std::fs::read_to_string(linux.join(file)).unwrap();
            for option in &options {
                let name = option.trim_start_matches('-');
                let wanted = if prefix == r"\-\-" {
                    format!("{prefix}{}", name.replace('-', r"\-"))
                } else {
                    format!("{prefix}{name}")
                };
                assert!(text.contains(&wanted), "{file} lacks {option}");
            }
        }
        assert!(answer(["--help".to_owned()].into_iter()).is_some());
        assert!(answer(["--minimized".to_owned()].into_iter()).is_none());
    }
}
