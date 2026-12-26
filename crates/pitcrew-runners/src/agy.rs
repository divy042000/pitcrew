//! Antigravity (`agy`) as a worker.
//!
//! Runs `agy --print` with `--output-format stream-json` and turns its lines
//! into pitcrew's events. The format was recorded from agy 1.6.1; lines this
//! code doesn't know are kept as `Raw` events instead of being guessed at, and
//! a run that ends without a result is reported as a failure. pitcrew never
//! reads agy's sign-in files; agy signs itself in (`agy login`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event, Permission, Usage};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::probe::find_program;
use crate::process::{self, End, Spec};
use crate::runner::{Canceller, Outcome, Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};

/// A prompt longer than this goes in a file, because a command line can't hold it.
const MAX_ARG_CHARS: usize = 20_000;
/// Tool names that write a file, as agy names them.
const WRITING_TOOLS: [&str; 6] = [
    "write_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
];
/// Where a tool's parameters name the file, as seen so far.
const PATH_KEYS: [&str; 4] = ["Path", "TargetFile", "AbsolutePath", "path"];

/// Antigravity as a worker.
#[derive(Debug, Clone)]
pub struct AgyRunner {
    name: String,
    path: Option<PathBuf>,
    env: Vec<(String, String)>,
}

impl AgyRunner {
    /// `path` is the full path to `agy`, for when it isn't on PATH.
    #[must_use]
    pub fn new(name: impl Into<String>, path: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path,
            env: Vec::new(),
        }
    }

    /// Settings given to the program, such as which account's folder it uses.
    #[must_use]
    pub fn with_env(mut self, env: impl IntoIterator<Item = (String, String)>) -> Self {
        self.env = env.into_iter().collect();
        self
    }

    fn program(&self, cwd: &Path) -> Option<PathBuf> {
        match &self.path {
            Some(path) => path.is_file().then(|| path.clone()),
            None => find_program("agy", cwd),
        }
    }
}

/// The command-line arguments for one run, and the folder to let agy read when
/// the prompt had to go in a file.
#[must_use]
pub fn arguments(request: &RunRequest, prompt_file: Option<&Path>) -> Vec<OsString> {
    let mode = match request.permission {
        Permission::ReadOnly => Some("plan"),
        Permission::Edit => Some("accept-edits"),
        Permission::Full => None,
    };
    let mut args: Vec<OsString> = Vec::new();
    let prompt = match prompt_file {
        Some(file) => {
            if let Some(dir) = file.parent() {
                args.extend(["--add-dir".into(), dir.into()]);
            }
            format!(
                "Your task is written in the file {}. Read it, then do what it says.",
                file.display()
            )
        }
        None => request.prompt.clone(),
    };
    // Headless agy ends its whole turn, with no result, the first time it tries a command
    // it was not allowed. Found when a worker listed a folder with a shell command.
    let limited = mode.is_some() && !request.commands.is_empty();
    let prompt = if mode.is_some() {
        let which = if limited {
            format!(
                "only these can run: {}. Any other command",
                request.commands.join("; ")
            )
        } else {
            "none can run. Trying one".to_string()
        };
        format!(
            "{prompt}\n\nShell commands: {which} ends your turn with no result, so explore with \
             list_dir, find_by_name, grep_search and read_file instead."
        )
    } else {
        prompt
    };
    // Attached with `=`, so a prompt that starts with a dash is still a prompt.
    args.push(format!("-p={prompt}").into());
    if let Some(model) = &request.model {
        args.extend(["--model".into(), model.into()]);
    }
    match mode {
        Some(mode) => args.extend(["--mode".into(), mode.into()]),
        None => args.push("--dangerously-skip-permissions".into()),
    }
    args.extend(["--output-format".into(), "stream-json".into()]);
    if let Some(id) = &request.resume {
        args.extend(["--conversation".into(), id.into()]);
    }
    if limited {
        // Headless agy can't ask, so it refuses every command it isn't told it may run.
        // Only these exact commands are allowed, for this session, and nothing is saved.
        let allow: Vec<String> = request
            .commands
            .iter()
            .map(|c| format!("command({c})"))
            .collect();
        let settings = serde_json::json!({"permissions": {"allow": allow}});
        args.extend(["--settings".into(), settings.to_string().into()]);
    }
    args
}

/// What the stream says, as events.
#[derive(Debug, Default)]
pub struct Stream {
    cwd: PathBuf,
    done: bool,
}

impl Stream {
    /// For a run in `cwd`; file paths agy reports are made relative to it.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            done: false,
        }
    }

    /// Whether the final result has been seen.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.done
    }

    /// Reads one output line.
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return vec![Event::Raw {
                line: line.to_string(),
            }];
        };
        match value["event"].as_str() {
            Some("init") => vec![Event::Started {
                session_id: text(&value["conversation_id"]),
                model: text(&value["init"]["model"]),
            }],
            Some("step_update") => self.step(&value["step_update"]),
            Some("result") => self.result(&value["result"]),
            _ => vec![Event::Raw {
                line: line.to_string(),
            }],
        }
    }

    fn step(&self, step: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        match (step["step_type"].as_str(), step["state"].as_str()) {
            (Some("agent_response"), _) => {
                if let Some(delta) = step["text_delta"].as_str().filter(|t| !t.trim().is_empty()) {
                    events.push(Event::Message {
                        text: delta.to_string(),
                    });
                }
            }
            (Some("tool"), Some("ACTIVE")) => {
                let tool = step["tool_name"].as_str().unwrap_or("tool").to_string();
                let input = step["tool_info"]["parameters"].clone();
                if WRITING_TOOLS.contains(&tool.as_str()) {
                    let named = PATH_KEYS.iter().find_map(|key| input[*key].as_str());
                    if let Some(path) = named.and_then(|p| relative(&self.cwd, p)) {
                        events.push(Event::FileChange { path });
                    }
                }
                events.insert(0, Event::ToolCall { tool, input });
            }
            _ => {}
        }
        events
    }

    fn result(&mut self, result: &Value) -> Vec<Event> {
        self.done = true;
        let mut events = vec![Event::Usage(usage(
            &result["usage"],
            &result["duration_seconds"],
        ))];
        let answer = result["response"].as_str().unwrap_or_default().trim_end();
        if result["status"].as_str() == Some("SUCCESS") {
            let denied = denied(&result["denied_actions"]);
            let text = match (answer.is_empty(), denied) {
                (true, Some(what)) => what,
                (false, Some(what)) => format!("{answer}\n\n{what}"),
                (_, None) => answer.to_string(),
            };
            events.push(Event::Completed { text });
            return events;
        }
        let why = result["error"]
            .as_str()
            .filter(|e| !e.is_empty())
            .unwrap_or(answer);
        let code = classify(why);
        if matches!(code, ErrorCode::RateLimited | ErrorCode::QuotaExhausted) {
            events.push(Event::RateLimited {
                resets_at_ms: None,
                message: first_line(why),
            });
        }
        events.push(Event::Failed {
            code,
            message: why.trim().to_string(),
        });
        events
    }
}

/// What agy was refused, if it was: a headless run can't ask, so it skips the step.
fn denied(actions: &Value) -> Option<String> {
    let names: Vec<String> = actions
        .as_array()?
        .iter()
        .filter_map(|a| a["action"].as_str().map(String::from))
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "agy was not allowed to do: {}. pitcrew allows only the card's own check commands; \
             anything else needs a permission rule in agy's settings.json.",
            names.join(", ")
        )
    })
}

fn text(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(String::from)
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

fn usage(usage: &Value, seconds: &Value) -> Usage {
    Usage {
        input_tokens: usage["input_tokens"].as_u64(),
        output_tokens: usage["output_tokens"].as_u64(),
        cache_read_tokens: usage["cache_read_tokens"].as_u64(),
        cost_usd_estimate: None,
        // Rounded to the millisecond; the value is small and never negative.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        duration_ms: seconds
            .as_f64()
            .map(|s| (s.max(0.0) * 1000.0).round() as u64),
    }
}

/// `path` relative to `cwd` with forward slashes, if it is inside it.
pub(crate) fn relative(cwd: &Path, path: &str) -> Option<String> {
    let flat = |s: &str| s.replace('\\', "/");
    let (cwd, path) = (flat(&cwd.to_string_lossy()), flat(path));
    let root = cwd.trim_end_matches('/');
    let (head, rest) = (path.get(..root.len())?, path.get(root.len()..)?);
    // Windows paths differ only by case.
    (head.eq_ignore_ascii_case(root) && rest.starts_with('/'))
        .then(|| rest.trim_start_matches('/').to_string())
        .filter(|r| !r.is_empty())
}

/// What kind of failure an error message from agy describes.
#[must_use]
pub fn classify(message: &str) -> ErrorCode {
    let m = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if has(&[
        "sign in",
        "signed in",
        "log in",
        "login",
        "unauthenticated",
        "not authenticated",
        "not logged in",
    ]) {
        ErrorCode::AuthRequired
    } else if has(&["weekly"]) && has(&["limit", "quota", "exhaust"]) {
        ErrorCode::QuotaExhausted
    } else if has(&[
        "quota",
        "rate limit",
        "limit reached",
        "exhausted",
        "too many requests",
        "429",
    ]) {
        ErrorCode::RateLimited
    } else {
        ErrorCode::CliError
    }
}

/// Milliseconds since the Unix epoch for an ISO 8601 time ending in `Z`, such as
/// `2026-12-21T02:13:15Z`.
#[must_use]
pub fn parse_time(stamp: &str) -> Option<u64> {
    let (date, time) = stamp.trim().strip_suffix('Z')?.split_once('T')?;
    let mut date = date.split('-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut clock = time.split(':').map(|n| n.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    u64::try_from(((days * 24 + hour) * 60 + minute) * 60 + second)
        .ok()
        .map(|secs| secs * 1000)
}

/// When agy's quota comes back, read from the output of `agy usage`: the time
/// for a limit that has run out, else the soonest one.
#[must_use]
pub fn reset_from_usage(output: &str) -> Option<u64> {
    let rows: Vec<(bool, u64)> = output
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let at = parse_time(cols.get(3)?)?;
            let left = cols
                .get(2)?
                .trim()
                .trim_end_matches('%')
                .parse::<f64>()
                .ok()?;
            Some((left <= 0.0, at))
        })
        .collect();
    let empty = rows.iter().filter(|(out, _)| *out).map(|(_, at)| *at).max();
    empty.or_else(|| rows.iter().map(|(_, at)| *at).min())
}

#[async_trait]
impl Runner for AgyRunner {
    fn name(&self) -> &str {
        &self.name
    }

    fn counts_whole_session(&self) -> bool {
        true
    }

    async fn probe(&self) -> Probe {
        let here = std::env::current_dir().unwrap_or_default();
        let Some(program) = self.program(&here) else {
            return Probe {
                installed: false,
                version: None,
                signed_in: SignedIn::Unknown,
            };
        };
        let ask = |args: &'static [&'static str]| {
            let spec = Spec {
                program: program.clone(),
                args: args.iter().map(Into::into).collect(),
                cwd: here.clone(),
                stdin: None,
                timeout: Duration::from_secs(20),
                keep_env: Vec::new(),
                env: self.env.clone(),
            };
            async move {
                let (_keep, never) = watch::channel(false);
                let mut out = String::new();
                let done = process::run(spec, never, |l| {
                    out.push_str(&l);
                    out.push('\n');
                })
                .await
                .ok()?;
                Some((done.end == End::Exited(Some(0)), out + &done.stderr))
            }
        };
        let version = ask(&["--version"])
            .await
            .map(|(_, out)| out.trim().to_string())
            .filter(|v| !v.is_empty());
        // `login --status` exits 0 when signed in and 1 when not.
        let signed_in = match ask(&["login", "--status"]).await {
            Some((true, _)) => SignedIn::Yes,
            Some((false, out)) if out.to_ascii_lowercase().contains("not signed in") => {
                SignedIn::No
            }
            _ => SignedIn::Unknown,
        };
        Probe {
            installed: true,
            version,
            signed_in,
        }
    }

    async fn meter(&self) -> Option<f64> {
        let here = std::env::current_dir().ok()?;
        let program = self.program(&here)?;
        meter_from_usage(&usage_output(&program, &here, self.env.clone()).await?)
    }

    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError> {
        let missing = |why: String| RunError {
            code: ErrorCode::CliMissing,
            message: why,
        };
        let program = self.program(&request.cwd).ok_or_else(|| {
            missing(format!(
                "agy was not found; install it or set runners.{}.path to agy's full path",
                self.name
            ))
        })?;
        // A prompt too long for a command line goes in a file agy may read.
        let long = request.prompt.chars().count() > MAX_ARG_CHARS;
        let prompt_file = if long {
            let dir = std::env::temp_dir().join(format!("pitcrew-task-{}", std::process::id()));
            std::fs::create_dir_all(&dir)
                .map_err(|e| missing(format!("no room for the task: {e}")))?;
            let file = dir.join(format!(
                "task-{}.md",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            std::fs::write(&file, &request.prompt)
                .map_err(|e| missing(format!("no room for the task: {e}")))?;
            Some(file)
        } else {
            None
        };
        let args = arguments(&request, prompt_file.as_deref());
        let spec = Spec {
            program: program.clone(),
            args,
            cwd: request.cwd.clone(),
            stdin: None,
            timeout: request.timeout,
            keep_env: Vec::new(),
            env: self.env.clone(),
        };
        let cwd = request.cwd.clone();
        let env = self.env.clone();
        let (cancel, cancelled) = watch::channel(false);
        let task = tokio::spawn(async move {
            let mut stream = Stream::new(&cwd);
            let mut sent: Vec<Event> = Vec::new();
            let finished =
                process::run(spec, cancelled, |line| sent.extend(stream.line(&line))).await;
            let mut outcome = Outcome::default();
            let done = stream.finished();
            let limited = sent.iter().any(|e| matches!(e, Event::RateLimited { .. }));
            if limited {
                // The stream doesn't say when the quota returns; agy usage does.
                let resets = quota_reset(&program, &cwd, env).await;
                for event in &mut sent {
                    if let Event::RateLimited { resets_at_ms, .. } = event {
                        *resets_at_ms = resets;
                    }
                }
            }
            if !done {
                sent.push(ending(finished));
            }
            for event in sent {
                outcome.record(&event);
                // Nobody listening is fine; the outcome still matters.
                let _ = events.send(event).await;
            }
            if let Some(file) = prompt_file {
                let _ = std::fs::remove_dir_all(file.parent().unwrap_or(&file));
            }
            outcome
        });
        Ok(RunHandle {
            canceller: Canceller(cancel),
            task,
        })
    }
}

/// When agy's quota comes back, from `agy usage`, if it says.
async fn quota_reset(program: &Path, cwd: &Path, env: Vec<(String, String)>) -> Option<u64> {
    reset_from_usage(&usage_output(program, cwd, env).await?)
}

/// What `agy usage` prints.
async fn usage_output(program: &Path, cwd: &Path, env: Vec<(String, String)>) -> Option<String> {
    let spec = Spec {
        program: program.to_path_buf(),
        args: vec!["usage".into()],
        cwd: cwd.to_path_buf(),
        stdin: None,
        timeout: Duration::from_secs(20),
        keep_env: Vec::new(),
        env,
    };
    let (_keep, never) = watch::channel(false);
    let mut out = String::new();
    process::run(spec, never, |l| {
        out.push_str(&l);
        out.push('\n');
    })
    .await
    .ok()?;
    Some(out)
}

/// The share of the five-hour limits spent, summed over model groups, so that a
/// job on any group moves it.
#[must_use]
pub fn meter_from_usage(output: &str) -> Option<f64> {
    let used: Vec<f64> = output
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            cols.get(1)?.contains("Five Hour").then_some(())?;
            let left = cols.get(2)?.trim().trim_end_matches('%');
            Some(1.0 - left.parse::<f64>().ok()? / 100.0)
        })
        .collect();
    (!used.is_empty()).then(|| used.iter().sum())
}

/// The failure to report when agy ended without a result line.
fn ending(finished: std::io::Result<process::Finished>) -> Event {
    let failed = |code, message: String| Event::Failed { code, message };
    match finished {
        Err(e) => failed(ErrorCode::CliError, format!("couldn't start agy: {e}")),
        Ok(f) => match f.end {
            End::TimedOut => failed(ErrorCode::Timeout, "the time limit passed".into()),
            End::Cancelled => failed(ErrorCode::Cancelled, "cancelled".into()),
            End::Exited(code) => {
                let how = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                let detail = f.stderr.trim();
                failed(
                    classify(detail),
                    format!("agy exited with {how} and no result: {detail}"),
                )
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDIT: &str = include_str!("../tests/fixtures/agy/edit.jsonl");
    const BAD_MODEL: &str = include_str!("../tests/fixtures/agy/bad_model.jsonl");
    const DENIED: &str = include_str!("../tests/fixtures/agy/command_denied.jsonl");

    fn events(recording: &str, cwd: &str) -> Vec<Event> {
        let mut stream = Stream::new(cwd);
        recording.lines().flat_map(|l| stream.line(l)).collect()
    }

    #[test]
    fn a_recorded_edit_becomes_started_tools_files_usage_and_an_answer() {
        let all = events(EDIT, "C:\\work");
        assert!(matches!(
            &all[0],
            Event::Started { session_id: Some(id), model: Some(m) }
                if id == "be779a43-b0ea-4747-91dc-447155b461c8" && m == "gemini-4-hydrogen-low"
        ));
        assert!(
            all.iter()
                .any(|e| matches!(e, Event::ToolCall { tool, .. } if tool == "write_file"))
        );
        assert!(all.iter().any(|e| *e
            == Event::FileChange {
                path: "hello.txt".into()
            }));
        let usage = all.iter().find_map(|e| match e {
            Event::Usage(u) => Some(u.clone()),
            _ => None,
        });
        let usage = usage.unwrap();
        assert_eq!(usage.input_tokens, Some(14551));
        assert_eq!(usage.output_tokens, Some(160));
        assert_eq!(usage.cache_read_tokens, Some(9966));
        assert_eq!(usage.duration_ms, Some(6827));
        assert_eq!(
            all.last(),
            Some(&Event::Completed {
                text: "done".into()
            })
        );
        assert_eq!(all.iter().filter(|e| e.is_terminal()).count(), 1);
    }

    #[test]
    fn a_file_outside_the_folder_is_a_tool_call_but_not_a_file_change() {
        let all = events(EDIT, "C:\\somewhere\\else");
        assert!(all.iter().any(|e| matches!(e, Event::ToolCall { .. })));
        assert!(!all.iter().any(|e| matches!(e, Event::FileChange { .. })));
        // Case and slashes don't matter on Windows.
        assert_eq!(
            relative(Path::new("c:/WORK/"), "C:\\work\\a\\b.rs"),
            Some("a/b.rs".into())
        );
        assert_eq!(relative(Path::new("C:\\work"), "C:\\workshop\\a.rs"), None);
    }

    #[test]
    fn a_bad_model_is_a_clear_failure_not_a_parse_error() {
        let all = events(BAD_MODEL, "C:\\work");
        let Some(Event::Failed { code, message }) = all.last() else {
            panic!("{all:?}");
        };
        assert_eq!(*code, ErrorCode::CliError);
        assert!(
            message.contains("not recognized as a known model"),
            "{message}"
        );
    }

    #[test]
    fn unknown_lines_are_kept_not_guessed_at() {
        let mut stream = Stream::new("w");
        assert!(matches!(&stream.line("hello")[..], [Event::Raw { .. }]));
        assert!(matches!(
            &stream.line(r#"{"event":"future"}"#)[..],
            [Event::Raw { .. }]
        ));
        assert!(!stream.finished());
    }

    #[test]
    fn limits_and_sign_in_problems_are_told_apart() {
        assert_eq!(
            classify("Please sign in to continue"),
            ErrorCode::AuthRequired
        );
        assert_eq!(classify("Five hour limit reached"), ErrorCode::RateLimited);
        assert_eq!(classify("429 Too Many Requests"), ErrorCode::RateLimited);
        assert_eq!(
            classify("weekly quota exhausted"),
            ErrorCode::QuotaExhausted
        );
        assert_eq!(classify("model not found"), ErrorCode::CliError);
        let limited = r#"{"event":"result","result":{"status":"ERROR","error":"Five hour limit reached","usage":{}}}"#;
        let all = events(limited, "w");
        assert!(matches!(
            &all[1],
            Event::RateLimited {
                resets_at_ms: None,
                ..
            }
        ));
        assert!(matches!(
            &all[2],
            Event::Failed {
                code: ErrorCode::RateLimited,
                ..
            }
        ));
    }

    #[test]
    fn the_reset_time_is_read_from_agy_usage() {
        // As recorded, with a limit that has run out added.
        let ok = "Gemini Models\tWeekly Limit Remaining\t100%\t2026-12-27T21:13:15Z\n\
                  Gemini Models\tFive Hour Limit Remaining\t100%\t2026-12-21T02:13:15Z\n";
        assert_eq!(reset_from_usage(ok), parse_time("2026-12-21T02:13:15Z"));
        let out = ok.replace("100%\t2026-12-21", "0%\t2026-12-21");
        assert_eq!(reset_from_usage(&out), parse_time("2026-12-21T02:13:15Z"));
        let weekly = ok.replace("100%\t2026-12-27", "0%\t2026-12-27");
        assert_eq!(
            reset_from_usage(&weekly),
            parse_time("2026-12-27T21:13:15Z")
        );
        assert_eq!(reset_from_usage("nothing useful"), None);
        let spent = ok.replace("100%\t2026-12-21", "75%\t2026-12-21");
        assert_eq!(meter_from_usage(&spent), Some(0.25));
        assert_eq!(meter_from_usage("nothing useful"), None);
        // 2026-12-21T00:00:00Z is 20,808 days after the epoch.
        assert_eq!(
            parse_time("2026-12-21T00:00:00Z"),
            Some(20_808 * 86_400_000)
        );
        assert_eq!(parse_time("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_time("tomorrow"), None);
    }

    #[test]
    fn a_command_agy_wasnt_allowed_to_run_is_explained_not_silent() {
        // Recorded: agy ended the turn "successfully" with no answer after a denial.
        let all = events(DENIED, "C:\\work");
        let Some(Event::Completed { text }) = all.last() else {
            panic!("{all:?}");
        };
        assert!(text.contains("not allowed to do: command"), "{text}");
        assert!(text.contains("settings.json"), "{text}");
    }

    #[test]
    fn the_cards_own_commands_are_allowed_for_the_session_only() {
        let mut req = request(Permission::Edit);
        req.commands = vec!["npm test".into(), "cargo test -p x".into()];
        let args: Vec<String> = arguments(&req, None)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let at = args.iter().position(|a| a == "--settings").unwrap();
        let settings: Value = serde_json::from_str(&args[at + 1]).unwrap();
        assert_eq!(
            settings["permissions"]["allow"],
            serde_json::json!(["command(npm test)", "command(cargo test -p x)"])
        );
        // Nothing to allow, nothing passed.
        let plain = arguments(&request(Permission::Edit), None);
        assert!(!plain.iter().any(|a| a == "--settings"));
    }

    #[test]
    fn the_worker_is_told_which_commands_can_run_so_it_does_not_end_its_turn() {
        let mut req = request(Permission::Edit);
        req.commands = vec!["npm test".into()];
        let args = arguments(&req, None);
        let prompt = args[0].to_string_lossy().into_owned();
        assert!(prompt.contains("only these can run: npm test"), "{prompt}");
        assert!(prompt.contains("list_dir"), "{prompt}");
        let plain = arguments(&request(Permission::Edit), None);
        assert!(plain[0].to_string_lossy().contains("none can run"));
    }

    fn request(permission: Permission) -> RunRequest {
        RunRequest {
            prompt: "- do it".into(),
            cwd: PathBuf::from("w"),
            model: Some("gemini-4-hydrogen-low".into()),
            permission,
            resume: Some("abc".into()),
            timeout: Duration::from_secs(1),
            commands: Vec::new(),
        }
    }

    #[test]
    fn the_arguments_match_what_agy_accepts() {
        let args: Vec<String> = arguments(&request(Permission::Edit), None)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args[0].starts_with("-p=- do it"), "{}", args[0]);
        assert_eq!(
            args[1..],
            [
                "--model",
                "gemini-4-hydrogen-low",
                "--mode",
                "accept-edits",
                "--output-format",
                "stream-json",
                "--conversation",
                "abc"
            ]
        );
        let plan = arguments(&request(Permission::ReadOnly), None);
        assert!(plan.iter().any(|a| a == "plan"));
        let mut open = request(Permission::Full);
        open.commands = vec!["npm test".into()];
        let full = arguments(&open, None);
        assert!(full.iter().any(|a| a == "--dangerously-skip-permissions"));
        assert!(!full.iter().any(|a| a == "--mode" || a == "--settings"));
        let long = arguments(&request(Permission::Edit), Some(Path::new("/t/task.md")));
        assert!(long.iter().any(|a| a == "--add-dir"));
        assert!(long[2].to_string_lossy().contains("/t/task.md"));
    }

    #[tokio::test]
    async fn a_missing_agy_is_reported_with_the_fix() {
        let runner = AgyRunner::new("agy", Some(PathBuf::from("no/such/agy")));
        assert!(!runner.probe().await.installed);
        let (tx, _rx) = mpsc::channel(4);
        let error = runner
            .start(request(Permission::Edit), tx)
            .await
            .map(|_| ())
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CliMissing);
        assert!(
            error.message.contains("runners.agy.path"),
            "{}",
            error.message
        );
    }
}
