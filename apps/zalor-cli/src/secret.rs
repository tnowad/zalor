//! The export password and the backup key: from a file, standard input, a prompt without echo,
//! or (with a warning) the command line, where other programs and the shell's history keep them.

use std::io::{IsTerminal as _, Read};
use std::path::Path;

use anyhow::{Context as _, bail};
use clap::ArgMatches;
use clap::parser::ValueSource;

/// Longer than any password or key: a wrong file is not read into memory.
const MAX_BYTES: u64 = 64 * 1024;

/// The arguments that are secrets, as `clap` names them.
const SECRETS: [&str; 2] = ["password", "key"];

/// The secret arguments given on the command line itself, not by the environment.
fn on_command_line(matches: &ArgMatches) -> Vec<&'static str> {
    if let Some((_, sub)) = matches.subcommand() {
        return on_command_line(sub);
    }
    SECRETS
        .into_iter()
        .filter(|id| {
            matches.try_contains_id(id).unwrap_or(false)
                && matches.value_source(id) == Some(ValueSource::CommandLine)
        })
        .collect()
}

/// Warns on standard error about each of them.
pub(crate) fn warn_exposed(matches: &ArgMatches) {
    for id in on_command_line(matches) {
        eprintln!(
            "warning: --{id} on the command line can be read by other programs and stays in the \
             shell's history; use --{id}-file or --ask-{id}."
        );
    }
}

/// Everything `from` holds, without the line breaks at its end.
fn read(from: impl Read) -> anyhow::Result<String> {
    let mut text = String::new();
    from.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .context("reading it")?;
    if text.len() as u64 > MAX_BYTES {
        bail!("it is too long");
    }
    text.truncate(text.trim_end_matches(['\r', '\n']).len());
    Ok(text)
}

/// What `--password-file` and `--key-file` name: a file, or `-` for standard input.
pub(crate) fn from_file(path: &Path) -> anyhow::Result<String> {
    if path == Path::new("-") {
        return read(std::io::stdin().lock()).context("standard input");
    }
    std::fs::File::open(path)
        .map_err(anyhow::Error::from)
        .and_then(read)
        .with_context(|| path.display().to_string())
}

/// Asks on the terminal without showing what is typed.
pub(crate) fn ask(what: &str) -> anyhow::Result<String> {
    rpassword::prompt_password(format!("{what}: ")).context("asking on the terminal")
}

/// [`ask`] twice: a slip in a new password would leave a file nobody can open.
pub(crate) fn ask_new(
    what: &str,
    mut ask: impl FnMut(&str) -> anyhow::Result<String>,
) -> anyhow::Result<String> {
    let first = ask(what)?;
    if ask(&format!("{what} again"))? != first {
        bail!("the two differ");
    }
    Ok(first)
}

/// The backup key: the prompt or the file if asked for, else what `--key` or the environment
/// gave, else a prompt when there is somebody to answer it.
pub(crate) fn backup_key(
    given: Option<String>,
    file: Option<&Path>,
    prompt: bool,
) -> anyhow::Result<String> {
    let key = match (prompt, file, given) {
        (true, ..) => ask("Backup key")?,
        (false, Some(file), _) => from_file(file)?,
        (false, None, Some(key)) => key,
        (false, None, None) if std::io::stdin().is_terminal() => ask("Backup key")?,
        (false, None, None) => {
            bail!("no backup key: give --key-file, --ask-key or set ZALOR_BACKUP_KEY")
        }
    };
    if key.is_empty() {
        bail!("the backup key is empty");
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;
    use crate::cli::Cli;

    fn matches(line: &str) -> ArgMatches {
        Cli::command()
            .try_get_matches_from(line.split(' '))
            .unwrap()
    }

    #[test]
    fn a_secret_on_the_command_line_is_noticed() {
        let cases = [
            (
                "zalor export --all -o a.zip --password x",
                &["password"][..],
            ),
            ("zalor export --all -o a.zip --password=x", &["password"]),
            ("zalor backup decrypt in out --key x", &["key"]),
            ("zalor export --all -o a.zip --password-file p", &[]),
            ("zalor export --all -o a.zip --ask-password", &[]),
            ("zalor backup decrypt in out --key-file -", &[]),
            ("zalor whoami", &[]),
        ];
        for (line, want) in cases {
            assert_eq!(on_command_line(&matches(line)), want, "{line}");
        }
    }

    #[test]
    fn a_file_gives_the_secret_without_its_line_break() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        std::fs::write(&path, " correct horse \r\n").unwrap();
        assert_eq!(from_file(&path).unwrap(), " correct horse ");
        assert!(from_file(&dir.path().join("none")).is_err());
        assert!(read(std::io::repeat(b'a')).is_err());
    }

    #[test]
    fn a_new_password_is_asked_twice() {
        let answers = |list: [&'static str; 2]| {
            let mut list = list.into_iter();
            move |_: &str| Ok(list.next().unwrap().to_owned())
        };
        assert_eq!(ask_new("P", answers(["a", "a"])).unwrap(), "a");
        assert!(ask_new("P", answers(["a", "b"])).is_err());
    }

    #[test]
    fn a_key_file_comes_before_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::fs::write(&path, "from-file\n").unwrap();
        let env = || Some("from-env".to_owned());
        assert_eq!(backup_key(env(), Some(&path), false).unwrap(), "from-file");
        assert_eq!(backup_key(env(), None, false).unwrap(), "from-env");
        assert!(backup_key(Some(String::new()), None, false).is_err());
    }
}
