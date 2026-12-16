//! Starting a CLI so that stopping it also stops everything it started.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use process_wrap::tokio::{CommandWrap, KillOnDrop};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until, timeout};

/// How long to keep reading output after the program has exited.
const DRAIN: Duration = Duration::from_secs(2);
/// How much of the error output is kept.
const STDERR_TAIL: usize = 8 * 1024;

/// A program to run.
#[derive(Debug, Clone)]
pub struct Spec {
    /// Program path or name.
    pub program: PathBuf,
    /// Arguments, passed as they are, without a shell.
    pub args: Vec<OsString>,
    /// Working folder.
    pub cwd: PathBuf,
    /// Text written to standard input, which is then closed.
    pub stdin: Option<String>,
    /// Longest the run may take.
    pub timeout: Duration,
    /// Secret-looking environment variables that may still be passed on.
    pub keep_env: Vec<String>,
    /// A command line for the system shell, instead of `program` and `args`.
    pub shell: Option<String>,
}

/// Why the program stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It exited by itself, with this code.
    Exited(Option<i32>),
    /// The time limit passed.
    TimedOut,
    /// Someone asked for it to stop.
    Cancelled,
}

/// The result of a run.
#[derive(Debug)]
pub struct Finished {
    /// Why it stopped.
    pub end: End,
    /// The last part of its error output.
    pub stderr: String,
}

#[cfg(windows)]
fn shell_command(line: &str) -> Command {
    let mut command = Command::new("cmd");
    // cmd does its own quoting, so the line must not be escaped for it.
    command.raw_arg(format!("/S /C \"{line}\""));
    command
}

#[cfg(not(windows))]
fn shell_command(line: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", line]);
    command
}

/// Whether a variable's name suggests it holds a credential.
#[must_use]
pub fn looks_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "API_KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PRIVATE_KEY",
        "ACCESS_KEY",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

/// Runs a program, passing each line of standard output to `on_line`. When it
/// ends, for any reason, every process it started is killed.
pub async fn run(
    spec: Spec,
    mut cancel: watch::Receiver<bool>,
    mut on_line: impl FnMut(String) + Send,
) -> io::Result<Finished> {
    let mut command = if let Some(line) = &spec.shell {
        shell_command(line)
    } else {
        let mut command = Command::new(&spec.program);
        command.args(spec.args.iter().map(OsStr::new));
        command
    };
    command
        .current_dir(&spec.cwd)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if looks_secret(&text) && !spec.keep_env.iter().any(|k| k.eq_ignore_ascii_case(&text)) {
            command.env_remove(&name);
        }
    }

    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(windows)]
    command.wrap(process_wrap::tokio::JobObject);
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
    let mut child = command.spawn()?;

    if let (Some(text), Some(mut stdin)) = (spec.stdin, child.stdin().take()) {
        tokio::spawn(async move {
            // The program may exit without reading; that isn't our error.
            let _ = stdin.write_all(text.as_bytes()).await;
        });
    }
    let stderr = child.stderr().take().map(|pipe| tokio::spawn(tail(pipe)));
    let stdout = child
        .stdout()
        .take()
        .ok_or_else(|| io::Error::other("no output pipe"))?;
    let mut lines = BufReader::new(stdout).split(b'\n');
    let mut open = true;
    let mut emit = |bytes: Vec<u8>| {
        let line = String::from_utf8_lossy(&bytes);
        let line = line.trim_end_matches('\r');
        if !line.is_empty() {
            on_line(line.to_string());
        }
    };

    let deadline = Instant::now() + spec.timeout;
    let mut cancellable = true;
    let end = loop {
        if *cancel.borrow() {
            break End::Cancelled;
        }
        tokio::select! {
            line = lines.next_segment(), if open => match line? {
                Some(bytes) => emit(bytes),
                None => open = false,
            },
            // Only the program itself; anything it left behind is killed below.
            status = child.inner_mut().wait() => break End::Exited(status?.code()),
            () = sleep_until(deadline) => break End::TimedOut,
            changed = cancel.changed(), if cancellable => cancellable = changed.is_ok(),
        }
    };

    // Fails when nothing is left to kill.
    let _ = child.start_kill();
    let _ = timeout(DRAIN, async {
        while open {
            match lines.next_segment().await {
                Ok(Some(bytes)) => emit(bytes),
                _ => open = false,
            }
        }
    })
    .await;
    let _ = timeout(DRAIN, child.wait()).await;
    let stderr = match stderr {
        Some(task) => timeout(DRAIN, task)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => String::new(),
    };
    Ok(Finished { end, stderr })
}

/// Reads a stream to its end, keeping only the last part.
async fn tail(mut pipe: impl tokio::io::AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0_u8; 4096];
    while let Ok(n) = pipe.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        kept.extend_from_slice(chunk.get(..n).unwrap_or_default());
        let excess = kept.len().saturating_sub(STDERR_TAIL);
        kept.drain(..excess);
    }
    String::from_utf8_lossy(&kept).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    /// A script that starts a child of its own. The child writes `late.txt`
    /// after about two seconds unless it is killed first.
    fn script(dir: &Path, parent_waits: bool, limit: Duration) -> Spec {
        let (program, args) = if cfg!(windows) {
            let wait = if parent_waits {
                "ping -n 30 127.0.0.1 >nul\r\n"
            } else {
                ""
            };
            fs::write(
                dir.join("outer.cmd"),
                format!("@echo off\r\nstart /b cmd /c .\\inner.cmd\r\necho started\r\n{wait}"),
            )
            .unwrap();
            fs::write(
                dir.join("inner.cmd"),
                "@ping -n 3 127.0.0.1 >nul\r\n@echo x> late.txt\r\n",
            )
            .unwrap();
            ("cmd", vec!["/C".into(), ".\\outer.cmd".into()])
        } else {
            let wait = if parent_waits { "sleep 30" } else { "" };
            let body = format!("(sleep 2; echo x > late.txt) &\necho started\n{wait}\n");
            fs::write(dir.join("outer.sh"), body).unwrap();
            ("sh", vec!["outer.sh".into()])
        };
        Spec {
            program: program.into(),
            args,
            cwd: dir.to_path_buf(),
            stdin: None,
            timeout: limit,
            keep_env: vec![],
            shell: None,
        }
    }

    async fn run_script(
        parent_waits: bool,
        limit: Duration,
        cancel_after: Option<Duration>,
    ) -> (End, Vec<String>, bool) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = watch::channel(false);
        if let Some(after) = cancel_after {
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                // Fails only if the run already ended, which the test would report.
                let _ = tx.send(true);
            });
        }
        let mut lines = Vec::new();
        let done = run(script(dir.path(), parent_waits, limit), rx, |l| {
            lines.push(l);
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_secs(4)).await;
        (done.end, lines, dir.path().join("late.txt").exists())
    }

    #[tokio::test]
    async fn cancelling_kills_grandchildren_too() {
        let cancel = Some(Duration::from_millis(500));
        let (end, lines, survived) = run_script(true, Duration::from_secs(60), cancel).await;
        assert_eq!(end, End::Cancelled);
        assert_eq!(lines, ["started"]);
        assert!(!survived, "a grandchild outlived the cancel");
    }

    #[tokio::test]
    async fn a_time_limit_ends_the_run() {
        // The limit is long enough for the grandchild to finish first, which
        // shows that the script does write its file when left alone.
        let (end, _, wrote) = run_script(true, Duration::from_secs(6), None).await;
        assert_eq!(end, End::TimedOut);
        assert!(wrote);
    }

    #[tokio::test]
    async fn processes_left_behind_after_exit_are_killed() {
        let (end, lines, survived) = run_script(false, Duration::from_secs(60), None).await;
        assert_eq!(end, End::Exited(Some(0)));
        assert_eq!(lines, ["started"]);
        assert!(!survived, "a grandchild outlived its parent");
    }

    #[test]
    fn credential_like_names_are_recognised() {
        for name in [
            "OPENAI_API_KEY",
            "github_token",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
        ] {
            assert!(looks_secret(name), "{name}");
        }
        for name in ["PATH", "HOME", "TOKENIZER_MODE", "CODEX_HOME"] {
            assert!(!looks_secret(name), "{name}");
        }
    }
}
