//! The program as a user runs it. No real AI CLI is started.

#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pitcrew"))
        .args(args)
        .current_dir(dir)
        // Where `init` looks for an Antigravity install; not the real one.
        .env("LOCALAPPDATA", dir.join("no-local-app-data"))
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    dir
}

#[test]
fn init_is_safe_to_repeat_and_names_the_right_hub_command() {
    let dir = repo();
    fs::write(dir.path().join(".gitignore"), "target/").unwrap();
    let first = run(dir.path(), &["init", "--hub", "codex"]);
    assert!(first.status.success(), "{}", text(&first));
    assert!(text(&first).contains("codex mcp add pitcrew -- pitcrew mcp"));
    let ignore = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
    assert!(
        ignore.starts_with("target/\n.pitcrew/worktrees/\n"),
        "{ignore}"
    );
    let config = fs::read_to_string(dir.path().join("pitcrew.toml")).unwrap();

    let again = run(dir.path(), &["init", "--hub", "agy"]);
    assert!(
        text(&again).contains("already says hub = \"codex\""),
        "{}",
        text(&again)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        ignore
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("pitcrew.toml")).unwrap(),
        config
    );
}

#[test]
fn status_logs_gc_and_config_check_work_on_a_new_project() {
    let dir = repo();
    assert!(text(&run(dir.path(), &["status"])).contains("no jobs yet"));
    assert!(text(&run(dir.path(), &["stats"])).contains("no finished attempts yet"));
    assert!(text(&run(dir.path(), &["inbox"])).contains("nothing is waiting"));
    assert!(text(&run(dir.path(), &["pause"])).contains("paused"));
    assert!(text(&run(dir.path(), &["resume"])).contains("resumed"));
    assert!(text(&run(dir.path(), &["resume"])).contains("not paused"));
    assert!(text(&run(dir.path(), &["digest"])).contains("waiting for approval: 0"));
    let bad = run(dir.path(), &["apply", "nonsense"]);
    assert!(text(&bad).contains("not a job id"), "{}", text(&bad));
    assert!(run(dir.path(), &["logs"]).status.success());
    assert!(text(&run(dir.path(), &["gc"])).contains("0 worktree(s) removed"));
    assert!(text(&run(dir.path(), &["config", "check"])).contains("is valid"));
    fs::write(dir.path().join("pitcrew.toml"), "hub = \"vim\"").unwrap();
    let bad = run(dir.path(), &["config", "check"]);
    assert!(!bad.status.success());
    assert!(
        text(&bad).contains("claude, codex or agy"),
        "{}",
        text(&bad)
    );
}

#[test]
fn doctor_fails_with_a_fix_when_a_cli_is_missing() {
    let dir = repo();
    let config = "[runners.claude]\npath = \"nope\"\n[runners.codex]\nenabled = true\npath = \"nope\"\n[runners.agy]\nenabled = true\npath = \"nope\"";
    fs::write(dir.path().join("pitcrew.toml"), config).unwrap();
    let out = run(dir.path(), &["doctor"]);
    assert!(!out.status.success());
    let text = text(&out);
    assert!(
        text.contains("FAIL  claude (hub): not found; install it"),
        "{text}"
    );
    assert!(text.contains("3 problem(s) found"), "{text}");
}

#[test]
fn outside_a_repository_the_error_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["init"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("git init"), "{}", text(&out));
}

#[test]
fn init_allows_the_commands_that_fit_the_project() {
    let dir = repo();
    fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    let out = run(dir.path(), &["init"]);
    assert!(out.status.success(), "{}", text(&out));
    insta::assert_snapshot!(fs::read_to_string(dir.path().join("pitcrew.toml")).unwrap());
    assert!(text(&run(dir.path(), &["config", "check"])).contains("is valid"));

    let plain = repo();
    let out = run(plain.path(), &["init"]);
    assert!(
        text(&out).contains("no test commands are allowed yet"),
        "{}",
        text(&out)
    );
    assert!(text(&run(plain.path(), &["config", "check"])).contains("is valid"));
}

#[test]
fn plugin_files_are_valid_json() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/claude-code");
    for file in [".claude-plugin/plugin.json", ".mcp.json"] {
        let text = fs::read_to_string(root.join(file)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value.is_object(), "{file}");
    }
    let manifest = fs::read_to_string(root.join(".claude-plugin/plugin.json")).unwrap();
    assert!(manifest.contains("\"name\": \"pitcrew\""));
    let servers = fs::read_to_string(root.join(".mcp.json")).unwrap();
    assert!(servers.contains("\"mcp\""));
}

#[test]
fn any_edit_cancels_the_charter_approval() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    let status = |dir: &Path| text(&run(dir, &["charter", "status"]));
    assert!(status(dir.path()).contains("not approved"));

    let approved = run(dir.path(), &["charter", "approve"]);
    assert!(approved.status.success(), "{}", text(&approved));
    assert!(text(&approved).contains("feature"), "{}", text(&approved));
    assert!(status(dir.path()).starts_with("approved"));

    let config = dir.path().join("pitcrew.toml");
    let text_now = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{text_now}\n# edited\n")).unwrap();
    assert!(status(dir.path()).contains("not approved"));

    // The charter document counts too.
    run(dir.path(), &["charter", "approve"]);
    assert!(status(dir.path()).starts_with("approved"));
    let doc = dir.path().join(".pitcrew/brain");
    fs::create_dir_all(&doc).unwrap();
    fs::write(doc.join("charter.md"), "never touch billing").unwrap();
    assert!(status(dir.path()).contains("not approved"));
}

#[test]
fn the_approval_stays_out_of_git() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    let ignore = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
    assert!(ignore.lines().any(|l| l == ".pitcrew/charter.approved"));
}

#[test]
fn a_paused_epic_shows_in_the_digest_until_unpaused() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    for at in 1..=3 {
        pitcrew::breaker::strike(dir.path(), "orders", "x", at).unwrap();
    }
    let digest = text(&run(dir.path(), &["digest", "--hours", "100000"]));
    assert!(
        digest.starts_with("paused after repeated failures: orders"),
        "{digest}"
    );

    let unpaused = run(dir.path(), &["unpause", "orders"]);
    assert!(
        text(&unpaused).contains("can start work again"),
        "{}",
        text(&unpaused)
    );
    let digest = text(&run(dir.path(), &["digest"]));
    assert!(!digest.contains("paused after"), "{digest}");
    assert!(text(&run(dir.path(), &["unpause", "orders"])).contains("wasn't paused"));
}

/// Twenty merged `tests` jobs in the project's database.
fn seed_merged(dir: &Path) -> Vec<pitcrew_core::Job> {
    let store = pitcrew_store::Store::open(&dir.join(".pitcrew/pitcrew.db")).unwrap();
    (0..20)
        .map(|i| {
            let mut job = pitcrew_core::Job::new(format!("c{i}"), "codex", 1);
            job.status = pitcrew_core::JobStatus::Merged;
            store.insert(&job).unwrap();
            store
                .record_attempt(&pitcrew_core::LedgerEntry {
                    job_id: job.id,
                    card_id: job.card_id.clone(),
                    cli: "codex".into(),
                    model: None,
                    difficulty: None,
                    risk: None,
                    attempt: 1,
                    status: pitcrew_core::JobStatus::Merged,
                    error: None,
                    usage: pitcrew_core::Usage::default(),
                    checked: true,
                    ended_ms: i,
                    pauses: 0,
                    kind: Some(pitcrew_core::CardKind::Tests),
                    role: None,
                    purpose: pitcrew_core::Purpose::Build,
                    ..pitcrew_core::LedgerEntry::blank("x")
                })
                .unwrap();
            job
        })
        .collect()
}

#[test]
fn a_clean_record_suggests_l2_and_a_flag_takes_it_back() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    let jobs = seed_merged(dir.path());

    let table = text(&run(dir.path(), &["autonomy"]));
    let line = table.lines().find(|l| l.starts_with("tests")).unwrap();
    assert!(line.contains("L1") && line.contains("20"), "{table}");
    assert!(line.contains("ready for L2"), "{table}");

    // Once it is trusted, a flag says how to take the trust back.
    let config = dir.path().join("pitcrew.toml");
    let now = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{now}\n[charter.autonomy]\ntests = \"L2\"\n"),
    )
    .unwrap();
    let flagged = run(
        dir.path(),
        &["flag", &jobs[19].id.to_string(), "broke the build"],
    );
    assert!(flagged.status.success(), "{}", text(&flagged));
    assert!(
        text(&flagged).contains("`tests = \"L1\"`"),
        "{}",
        text(&flagged)
    );

    let table = text(&run(dir.path(), &["autonomy"]));
    let line = table.lines().find(|l| l.starts_with("tests")).unwrap();
    assert!(
        line.contains("L2") && !line.contains("ready for"),
        "{table}"
    );
    assert!(line.contains("19"), "{table}");
}

#[test]
fn only_a_merged_job_can_be_flagged() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    let job = pitcrew_core::Job::new("c1", "codex", 1);
    store.insert(&job).unwrap();
    let out = run(dir.path(), &["flag", &job.id.to_string(), "why"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("only a merged job"), "{}", text(&out));
}

#[test]
fn conventions_are_written_into_the_instruction_files() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());
    let missing = run(dir.path(), &["sync-instructions"]);
    assert!(!missing.status.success());
    assert!(text(&missing).contains("write"), "{}", text(&missing));

    fs::write(
        dir.path().join(".pitcrew/brain/conventions.md"),
        "Use snake_case.\n",
    )
    .unwrap();
    fs::write(dir.path().join("CLAUDE.md"), "# My own notes\nkeep this\n").unwrap();
    let first = text(&run(dir.path(), &["sync-instructions"]));
    assert!(first.contains("updated CLAUDE.md"), "{first}");
    assert!(first.contains("skipped AGENTS.md"), "{first}");
    assert!(!dir.path().join("AGENTS.md").exists());
    let claude = fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(
        claude.starts_with("# My own notes\nkeep this\n"),
        "{claude}"
    );
    assert!(claude.contains("Use snake_case."), "{claude}");

    let again = text(&run(dir.path(), &["sync-instructions"]));
    assert!(again.contains("unchanged CLAUDE.md"), "{again}");

    let created = text(&run(dir.path(), &["sync-instructions", "--create"]));
    assert!(
        created.contains("updated AGENTS.md") && created.contains("updated GEMINI.md"),
        "{created}"
    );
    assert!(
        fs::read_to_string(dir.path().join("GEMINI.md"))
            .unwrap()
            .contains("Use snake_case.")
    );
}

#[test]
fn init_turns_background_work_on_only_when_asked() {
    let plain = repo();
    assert!(run(plain.path(), &["init"]).status.success());
    let config = fs::read_to_string(plain.path().join("pitcrew.toml")).unwrap();
    assert!(!config.contains("[backlog]"), "{config}");

    let asked = repo();
    assert!(
        run(asked.path(), &["init", "--background"])
            .status
            .success()
    );
    let config = fs::read_to_string(asked.path().join("pitcrew.toml")).unwrap();
    assert!(
        config.contains("[backlog]") && config.contains("enabled = true"),
        "{config}"
    );
}

#[test]
fn doctor_does_not_fail_on_a_cli_nothing_uses() {
    let dir = repo();
    // Claude is the hub and is missing; Codex and Antigravity are missing too,
    // but nothing names them, so only the hub is a problem.
    let config = "[runners.claude]\npath = \"nope\"\n[runners.codex]\npath = \"nope\"\n[runners.agy]\npath = \"nope\"";
    fs::write(dir.path().join("pitcrew.toml"), config).unwrap();
    let text = text(&run(dir.path(), &["doctor"]));
    assert!(text.contains("skip  codex: not installed"), "{text}");
    assert!(text.contains("skip  agy: not installed"), "{text}");
    assert!(text.contains("1 problem(s) found"), "{text}");
}

#[test]
fn init_writes_the_path_of_an_antigravity_that_is_not_on_path() {
    let dir = repo();
    let agy = dir.path().join("no-local-app-data/agy/bin");
    fs::create_dir_all(&agy).unwrap();
    fs::write(agy.join("agy.exe"), "").unwrap();
    // A real Antigravity on the PATH would make `init` skip the setting.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::env::split_paths(&path).filter(|d| {
        !["agy", "agy.exe", "agy.cmd"]
            .iter()
            .any(|name| d.join(name).is_file())
    }))
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pitcrew"))
        .arg("init")
        .current_dir(dir.path())
        .env("LOCALAPPDATA", dir.path().join("no-local-app-data"))
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let config = fs::read_to_string(dir.path().join("pitcrew.toml")).unwrap();
    assert!(config.contains("[runners.agy]"), "{config}");
    assert!(config.contains("agy/bin/agy.exe"), "{config}");
    assert!(!config.contains('\\'), "forward slashes only: {config}");
}

#[test]
fn doctor_says_the_configuration_is_valid() {
    let dir = repo();
    let config = "[runners.claude]\npath = \"nope\"";
    fs::write(dir.path().join("pitcrew.toml"), config).unwrap();
    assert!(text(&run(dir.path(), &["doctor"])).contains("ok    pitcrew.toml: valid"));
}

#[test]
fn a_timeout_outside_a_day_is_refused() {
    let dir = repo();
    fs::write(
        dir.path().join("pitcrew.toml"),
        "[runners.agy]\ntimeout_minutes = 0",
    )
    .unwrap();
    let out = run(dir.path(), &["config", "check"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("timeout_minutes"), "{}", text(&out));
}

#[test]
fn skills_add_list_remove_and_skip_user_folders() {
    let dir = repo();
    assert!(run(dir.path(), &["init"]).status.success());

    let skill_src = dir.path().join("my-skill.md");
    let skill_body = "---\nname: my-skill\ndescription: Checks formatting\n---\nRun fmt.\n";
    fs::write(&skill_src, skill_body).unwrap();

    let added = run(
        dir.path(),
        &["skills", "add", "my-skill", skill_src.to_str().unwrap()],
    );
    assert!(added.status.success(), "{}", text(&added));
    assert!(text(&added).contains("written .claude/skills/my-skill"));

    let managed_dir = dir.path().join(".claude/skills/my-skill");
    assert_eq!(
        fs::read_to_string(managed_dir.join("SKILL.md")).unwrap(),
        skill_body
    );
    assert!(managed_dir.join(".pitcrew-managed").exists());

    let listed = text(&run(dir.path(), &["skills", "list"]));
    assert!(
        listed.contains("my-skill")
            && listed.contains("Checks formatting")
            && listed.contains(&format!("{} chars", skill_body.chars().count())),
        "{listed}"
    );

    let removed = run(dir.path(), &["skills", "remove", "my-skill"]);
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(text(&removed).contains("removed .claude/skills/my-skill"));
    assert!(!managed_dir.exists());

    // Pre-existing user folder without `.pitcrew-managed` is left alone and reported as skipped.
    let user_dir = dir.path().join(".claude/skills/user-skill");
    fs::create_dir_all(&user_dir).unwrap();
    fs::write(user_dir.join("SKILL.md"), "user owned\n").unwrap();

    let user_src = dir.path().join("user-skill.md");
    fs::write(
        &user_src,
        "---\nname: user-skill\ndescription: Brain copy\n---\nBrain body.\n",
    )
    .unwrap();
    let added_user = run(
        dir.path(),
        &["skills", "add", "user-skill", user_src.to_str().unwrap()],
    );
    assert!(added_user.status.success(), "{}", text(&added_user));
    assert!(
        text(&added_user).contains("skipped .claude/skills/user-skill"),
        "{}",
        text(&added_user)
    );
    assert_eq!(
        fs::read_to_string(user_dir.join("SKILL.md")).unwrap(),
        "user owned\n"
    );
    assert!(!user_dir.join(".pitcrew-managed").exists());
}
