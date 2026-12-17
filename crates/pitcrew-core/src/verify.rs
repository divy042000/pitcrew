//! Which commands pitcrew may run on your machine.
//!
//! Acceptance commands are written by an AI and run without a sandbox, so only
//! commands that start with an allowed entry are run, and never through a shell.
//! This limits what a card can ask for. It is not a sandbox: an allowed test
//! runner still executes the code under test.

/// Characters a shell would treat specially. pitcrew runs no shell, so a command
/// holding one would not do what it appears to.
const SHELL_CHARS: [char; 11] = ['&', '|', ';', '<', '>', '`', '$', '%', '^', '\n', '\r'];

/// Why a command was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// Nothing to run.
    #[error("the command is empty")]
    Empty,
    /// Holds shell syntax.
    #[error("`{0}` uses shell syntax; give one plain command, without pipes, `&&` or variables")]
    Shell(String),
    /// A quote is never closed.
    #[error("`{0}` has a quote that is never closed")]
    Quote(String),
    /// Not on the list.
    #[error(
        "`{command}` isn't allowed; add how it starts to `[verify] allow` in pitcrew.toml \
         (allowed now: {allowed})"
    )]
    NotAllowed {
        /// The refused command.
        command: String,
        /// The current list, for the message.
        allowed: String,
    },
}

/// Splits a command into words. Single and double quotes group words; a
/// backslash is an ordinary character, so Windows paths work.
pub fn words(command: &str) -> Result<Vec<String>, CommandError> {
    if command.contains(SHELL_CHARS) {
        return Err(CommandError::Shell(command.to_string()));
    }
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            Some(_) | None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(CommandError::Quote(command.to_string()));
    }
    words.extend(word);
    if words.first().is_none_or(String::is_empty) {
        return Err(CommandError::Empty);
    }
    Ok(words)
}

/// Splits `command` and checks that it starts with one of the `allow` entries,
/// word for word. An empty list allows nothing.
pub fn check(command: &str, allow: &[String]) -> Result<Vec<String>, CommandError> {
    let wanted = words(command)?;
    let listed = allow
        .iter()
        .filter_map(|entry| words(entry).ok())
        .any(|entry| wanted.starts_with(&entry));
    if listed {
        return Ok(wanted);
    }
    Err(CommandError::NotAllowed {
        command: command.to_string(),
        allowed: if allow.is_empty() {
            "nothing".to_string()
        } else {
            allow.join(", ")
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow() -> Vec<String> {
        vec!["cargo test".into(), "npm run lint".into()]
    }

    #[test]
    fn allowed_commands_are_split_into_words() {
        assert_eq!(
            check("cargo test -p core -- \"two words\"", &allow()).unwrap(),
            ["cargo", "test", "-p", "core", "--", "two words"]
        );
        assert_eq!(words(r"a C:\x\y.txt ''").unwrap(), ["a", r"C:\x\y.txt", ""]);
    }

    #[test]
    fn only_whole_leading_words_count() {
        for bad in [
            "cargo testx",
            "cargo build",
            "cargo",
            "carg test",
            "x cargo test",
            "npm run",
        ] {
            assert!(
                matches!(check(bad, &allow()), Err(CommandError::NotAllowed { .. })),
                "{bad}"
            );
        }
        assert!(matches!(
            check("cargo test", &[]),
            Err(CommandError::NotAllowed { .. })
        ));
    }

    #[test]
    fn chaining_and_substitution_tricks_are_refused() {
        for bad in [
            "cargo test && rm -rf .",
            "cargo test & del x",
            "cargo test; rm x",
            "cargo test | sh",
            "cargo test > ~/.profile",
            "cargo test < x",
            "cargo test `id`",
            "cargo test $(id)",
            "cargo test %COMSPEC%",
            "cargo test ^& del x",
            "cargo test\nrm x",
            "cargo test \"&\"",
        ] {
            assert!(
                matches!(check(bad, &allow()), Err(CommandError::Shell(_))),
                "{bad:?}"
            );
        }
        assert!(matches!(words("a \"b"), Err(CommandError::Quote(_))));
        assert!(matches!(words("  "), Err(CommandError::Empty)));
        assert!(matches!(words("\"\" x"), Err(CommandError::Empty)));
    }
}
