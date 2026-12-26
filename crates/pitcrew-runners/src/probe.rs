//! Finding a CLI and asking it about itself with its documented commands.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::watch;

use crate::process::{self, End, Spec};
use crate::runner::{Probe, SignedIn};

/// Longest a status command may take.
const LIMIT: Duration = Duration::from_secs(30);

/// The program to run for `name`: the configured path, or a PATH lookup.
#[must_use]
pub fn locate(name: &str, configured: Option<&Path>) -> Option<PathBuf> {
    match configured {
        Some(path) => path.is_file().then(|| path.to_path_buf()),
        None => which::which(name).ok(),
    }
}

/// Finds `program` for running inside `cwd`. A bare name is looked up on PATH
/// only, never in `cwd`, so a file left in a worktree can't replace a real
/// program. A name with a folder in it, such as `./gradlew`, is relative to `cwd`.
#[must_use]
pub fn find_program(program: &str, cwd: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    // Relative PATH entries would be read from the current folder.
    let absolute = std::env::split_paths(&path).filter(|p| p.is_absolute());
    let path = std::env::join_paths(absolute).ok()?;
    which::which_in(program, Some(path), cwd).ok()
}

/// Runs a command and returns whether it succeeded and everything it printed.
async fn ask(program: &Path, args: &[&str], env: &[(String, String)]) -> Option<(bool, String)> {
    let spec = Spec {
        program: program.to_path_buf(),
        args: args.iter().map(Into::into).collect(),
        cwd: std::env::current_dir().ok()?,
        stdin: None,
        timeout: LIMIT,
        keep_env: Vec::new(),
        env: env.to_vec(),
    };
    let (_keep, never) = watch::channel(false);
    let mut text = String::new();
    let done = process::run(spec, never, |line| {
        text.push_str(&line);
        text.push('\n');
    })
    .await
    .ok()?;
    text.push_str(&done.stderr);
    Some((done.end == End::Exited(Some(0)), text))
}

/// Reads a sign-in answer from a status command's output.
fn signed_in(cli: &str, success: bool, output: &str) -> SignedIn {
    let output = output.to_ascii_lowercase();
    match cli {
        "codex" if output.contains("not logged in") => SignedIn::No,
        "codex" if success && output.contains("logged in") => SignedIn::Yes,
        "claude" if output.contains("\"loggedin\": true") => SignedIn::Yes,
        "claude" if output.contains("\"loggedin\": false") => SignedIn::No,
        "agy" if output.contains("sign in") => SignedIn::No,
        "agy" if success => SignedIn::Yes,
        _ => SignedIn::Unknown,
    }
}

/// Checks a built-in CLI: `claude`, `codex` or `agy`.
pub async fn probe_cli(cli: &str, configured: Option<&Path>) -> Probe {
    probe_cli_as(cli, configured, &[]).await
}

/// `probe_cli` for one account, whose sign-in folder is set in `env`.
pub async fn probe_cli_as(cli: &str, configured: Option<&Path>, env: &[(String, String)]) -> Probe {
    let Some(program) = locate(cli, configured) else {
        return Probe {
            installed: false,
            version: None,
            signed_in: SignedIn::Unknown,
        };
    };
    let version = ask(&program, &["--version"], env)
        .await
        .and_then(|(ok, text)| ok.then(|| text.lines().next().unwrap_or_default().to_string()));
    let status: Option<&[&str]> = match cli {
        "codex" => Some(&["login", "status"]),
        "agy" => Some(&["login", "--status"]),
        "claude" => Some(&["auth", "status"]),
        _ => None,
    };
    let signed_in = match status {
        Some(args) => ask(&program, args, env)
            .await
            .map_or(SignedIn::Unknown, |(ok, text)| signed_in(cli, ok, &text)),
        None => SignedIn::Unknown,
    };
    Probe {
        installed: true,
        version,
        signed_in,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_answers_are_read_from_real_messages() {
        assert_eq!(signed_in("codex", false, "Not logged in"), SignedIn::No);
        assert_eq!(
            signed_in("codex", true, "Logged in using ChatGPT"),
            SignedIn::Yes
        );
        let agy = "Error: Please sign in to view account usage.";
        assert_eq!(signed_in("agy", false, agy), SignedIn::No);
        assert_eq!(signed_in("agy", false, "network error"), SignedIn::Unknown);
        assert_eq!(signed_in("claude", true, ""), SignedIn::Unknown);
        let claude = "{\n  \"loggedIn\": true,\n";
        assert_eq!(signed_in("claude", true, claude), SignedIn::Yes);
    }

    #[test]
    fn a_program_in_the_working_folder_does_not_replace_one_on_path() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "git",
            "git.exe",
            "git.cmd",
            "git.bat",
            "only-here",
            "only-here.cmd",
        ] {
            let file = dir.path().join(name);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let git = find_program("git", dir.path()).unwrap();
        assert!(!git.starts_with(dir.path()), "{}", git.display());
        assert_eq!(find_program("only-here", dir.path()), None);
        let relative = find_program("./only-here", dir.path());
        assert!(relative.is_some() || cfg!(windows));
    }

    #[tokio::test]
    async fn a_missing_program_is_not_installed() {
        let probe = probe_cli("codex", Some(Path::new("no/such/program"))).await;
        assert!(!probe.installed);
    }
}
