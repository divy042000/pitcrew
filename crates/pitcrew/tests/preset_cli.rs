//! End-to-end tests for `pitcrew preset` using a child process with an isolated `PITCREW_HOME`.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const SAMPLE_TOML: &str = "\
# keep comment
config_version = 1
hub = \"claude\"

[verify]
allow = [\"cargo test\", \"cargo clippy\"]

[org.svp]
kind = \"principal\"
staff = [\"claude:opus\"]

[org.lead]
kind = \"lead\"
staff = [\"codex:mid\"]

[org.eng]
kind = \"engineer\"
staff = [\"codex:low\"]

[runners.codex]
max_parallel = 4
path = \"/usr/local/bin/codex\"
command = [\"codex\", \"--danger\"]
env = { HOME = \"/home/alice/.codex\" }
";

fn run(dir: &Path, pitcrew_home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pitcrew"))
        .args(args)
        .current_dir(dir)
        .env("PITCREW_HOME", pitcrew_home)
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

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn setup_repo() -> tempfile::TempDir {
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
    write_file(&dir.path().join("pitcrew.toml"), SAMPLE_TOML);
    write_file(
        &dir.path().join(".pitcrew/brain/skills/rust-check/SKILL.md"),
        "---\nname: rust-check\ndescription: Run Rust checks.\n---\n# Body\n",
    );
    write_file(
        &dir.path().join(".pitcrew/brain/conventions.md"),
        "# Conventions\nUse rustfmt.\n",
    );
    write_file(
        &dir.path().join(".pitcrew/brain/charter.md"),
        "# Charter\nAlways review.\n",
    );
    write_file(
        &dir.path().join(".pitcrew/dashboard.json"),
        "{\"theme\":\"dark\"}\n",
    );
    dir
}

#[test]
fn save_list_show_and_delete_round_trip() {
    let repo = setup_repo();
    let home = tempfile::tempdir().unwrap();

    let empty = run(repo.path(), home.path(), &["preset", "list"]);
    assert!(empty.status.success(), "{}", text(&empty));
    assert!(
        text(&empty).contains("no presets yet. Save one with: pitcrew preset save <name>"),
        "{}",
        text(&empty)
    );

    let saved = run(
        repo.path(),
        home.path(),
        &["preset", "save", "rust-team", "--description", "Rust setup"],
    );
    assert!(saved.status.success(), "{}", text(&saved));
    let saved_text = text(&saved);
    let expected_dir = home.path().join("presets").join("rust-team");
    assert!(
        saved_text.contains(&format!(
            "saved preset rust-team to {}",
            expected_dir.display()
        )),
        "{saved_text}"
    );
    assert!(saved_text.contains("saved:"), "{saved_text}");
    assert!(saved_text.contains("left out:"), "{saved_text}");

    let saved_toml = fs::read_to_string(expected_dir.join("pitcrew.toml")).unwrap();
    assert!(!saved_toml.contains("path ="), "{saved_toml}");
    assert!(!saved_toml.contains("/usr/local/bin/codex"), "{saved_toml}");
    assert!(!saved_toml.contains("command ="), "{saved_toml}");
    assert!(!saved_toml.contains("env ="), "{saved_toml}");
    assert!(saved_toml.contains("max_parallel = 4"), "{saved_toml}");

    let listed = run(repo.path(), home.path(), &["preset", "list"]);
    assert!(listed.status.success(), "{}", text(&listed));
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout).trim(),
        "rust-team  Rust setup  (1 skills, 2 verify commands)"
    );

    let shown = run(repo.path(), home.path(), &["preset", "show", "rust-team"]);
    assert!(shown.status.success(), "{}", text(&shown));
    let shown_text = text(&shown);
    assert!(shown_text.contains("Rust setup"), "{shown_text}");
    assert!(
        shown_text
            .contains("verify commands it allows (they run on your computer without a sandbox):"),
        "{shown_text}"
    );
    assert!(shown_text.contains("cargo test"), "{shown_text}");
    assert!(shown_text.contains("cargo clippy"), "{shown_text}");
    assert!(shown_text.contains("lead, svp"), "{shown_text}");
    assert!(shown_text.contains("codex"), "{shown_text}");
    assert!(shown_text.contains("rust-check"), "{shown_text}");
    assert!(shown_text.contains("conventions: yes"), "{shown_text}");
    assert!(shown_text.contains("charter text: yes"), "{shown_text}");
    assert!(
        shown_text.contains("dashboard settings: yes"),
        "{shown_text}"
    );

    let deleted = run(repo.path(), home.path(), &["preset", "delete", "rust-team"]);
    assert!(deleted.status.success(), "{}", text(&deleted));
    assert!(
        text(&deleted).contains("deleted preset rust-team"),
        "{}",
        text(&deleted)
    );
    assert!(!expected_dir.exists());

    let after = run(repo.path(), home.path(), &["preset", "list"]);
    assert!(after.status.success(), "{}", text(&after));
    assert!(
        text(&after).contains("no presets yet. Save one with: pitcrew preset save <name>"),
        "{}",
        text(&after)
    );
}

#[test]
fn duplicate_save_requires_force() {
    let repo = setup_repo();
    let home = tempfile::tempdir().unwrap();

    let first = run(
        repo.path(),
        home.path(),
        &["preset", "save", "team", "--description", "first"],
    );
    assert!(first.status.success(), "{}", text(&first));

    let second = run(
        repo.path(),
        home.path(),
        &["preset", "save", "team", "--description", "second"],
    );
    assert!(!second.status.success(), "{}", text(&second));
    assert!(
        text(&second).contains("already exists"),
        "{}",
        text(&second)
    );

    let forced = run(
        repo.path(),
        home.path(),
        &[
            "preset",
            "save",
            "team",
            "--description",
            "second",
            "--force",
        ],
    );
    assert!(forced.status.success(), "{}", text(&forced));

    let shown = run(repo.path(), home.path(), &["preset", "show", "team"]);
    assert!(shown.status.success(), "{}", text(&shown));
    assert!(text(&shown).contains("second"), "{}", text(&shown));
}

#[test]
fn invalid_name_and_missing_preset_fail_clearly() {
    let repo = setup_repo();
    let home = tempfile::tempdir().unwrap();

    let bad_save = run(repo.path(), home.path(), &["preset", "save", "../escape"]);
    assert!(!bad_save.status.success(), "{}", text(&bad_save));
    assert!(text(&bad_save).contains("invalid"), "{}", text(&bad_save));

    let bad_show = run(repo.path(), home.path(), &["preset", "show", "../escape"]);
    assert!(!bad_show.status.success(), "{}", text(&bad_show));
    assert!(text(&bad_show).contains("invalid"), "{}", text(&bad_show));

    let bad_delete = run(repo.path(), home.path(), &["preset", "delete", "../escape"]);
    assert!(!bad_delete.status.success(), "{}", text(&bad_delete));
    assert!(
        text(&bad_delete).contains("invalid"),
        "{}",
        text(&bad_delete)
    );

    let missing = run(repo.path(), home.path(), &["preset", "show", "nope"]);
    assert!(!missing.status.success(), "{}", text(&missing));
    assert!(
        text(&missing).contains("does not exist"),
        "{}",
        text(&missing)
    );
}

fn init_empty_repo() -> tempfile::TempDir {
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
fn apply_preview_writes_nothing_and_lists_verify_commands() {
    let src = setup_repo();
    let dst = init_empty_repo();
    let home = tempfile::tempdir().unwrap();

    let saved = run(src.path(), home.path(), &["preset", "save", "rust-team"]);
    assert!(saved.status.success(), "{}", text(&saved));

    let preview = run(dst.path(), home.path(), &["preset", "apply", "rust-team"]);
    assert!(preview.status.success(), "{}", text(&preview));
    let out = text(&preview);
    assert!(out.contains("Applying preset rust-team to"), "{out}");
    assert!(out.contains("create  pitcrew.toml"), "{out}");
    assert!(
        out.contains("create  .pitcrew/brain/skills/rust-check"),
        "{out}"
    );
    assert!(
        out.contains("These commands would be allowed to run on your computer, without a sandbox:"),
        "{out}"
    );
    assert!(out.contains("cargo test"), "{out}");
    assert!(out.contains("cargo clippy"), "{out}");
    assert!(
        out.contains("Nothing was changed. Run again with --yes to apply it."),
        "{out}"
    );

    assert!(!dst.path().join("pitcrew.toml").exists());
    assert!(!dst.path().join(".pitcrew").exists());
    assert!(!dst.path().join(".claude").exists());
}

#[test]
fn apply_with_yes_creates_files_syncs_skills_and_never_approves_charter() {
    let src = setup_repo();
    let dst = init_empty_repo();
    let home = tempfile::tempdir().unwrap();

    let saved = run(src.path(), home.path(), &["preset", "save", "rust-team"]);
    assert!(saved.status.success(), "{}", text(&saved));

    let applied = run(
        dst.path(),
        home.path(),
        &["preset", "apply", "rust-team", "--yes"],
    );
    assert!(applied.status.success(), "{}", text(&applied));
    let out = text(&applied);
    assert!(
        out.contains("applied. Read the commands above, then run: pitcrew charter approve"),
        "{out}"
    );

    assert!(dst.path().join("pitcrew.toml").is_file());
    assert!(
        dst.path()
            .join(".pitcrew/brain/skills/rust-check/SKILL.md")
            .is_file()
    );
    assert!(
        dst.path()
            .join(".claude/skills/rust-check/SKILL.md")
            .is_file()
    );
    assert!(dst.path().join(".pitcrew/brain/cards").is_dir());
    assert!(dst.path().join(".pitcrew/brain/decisions").is_dir());
    assert!(dst.path().join(".pitcrew/brain/notes").is_dir());
    assert!(dst.path().join(".gitignore").is_file());
    assert!(!dst.path().join(".pitcrew/charter.approved").exists());
}

#[test]
fn apply_onto_existing_config_requires_replace_and_keeps_backup() {
    let src = setup_repo();
    let dst = init_empty_repo();
    let home = tempfile::tempdir().unwrap();
    let old_toml = "config_version = 1\nhub = \"codex\"\n";
    write_file(&dst.path().join("pitcrew.toml"), old_toml);

    let saved = run(src.path(), home.path(), &["preset", "save", "rust-team"]);
    assert!(saved.status.success(), "{}", text(&saved));

    let refused = run(
        dst.path(),
        home.path(),
        &["preset", "apply", "rust-team", "--yes"],
    );
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(text(&refused).contains("--replace"), "{}", text(&refused));
    assert_eq!(
        fs::read_to_string(dst.path().join("pitcrew.toml")).unwrap(),
        old_toml
    );
    assert!(!dst.path().join("pitcrew.toml.bak").exists());

    let replaced = run(
        dst.path(),
        home.path(),
        &["preset", "apply", "rust-team", "--replace", "--yes"],
    );
    assert!(replaced.status.success(), "{}", text(&replaced));
    assert_eq!(
        fs::read_to_string(dst.path().join("pitcrew.toml.bak")).unwrap(),
        old_toml
    );
    let new_toml = fs::read_to_string(dst.path().join("pitcrew.toml")).unwrap();
    assert!(new_toml.contains("hub = \"claude\""), "{new_toml}");
    assert!(!dst.path().join(".pitcrew/charter.approved").exists());
}

#[test]
fn apply_missing_preset_fails_clearly() {
    let dst = init_empty_repo();
    let home = tempfile::tempdir().unwrap();

    let missing = run(dst.path(), home.path(), &["preset", "apply", "nope"]);
    assert!(!missing.status.success(), "{}", text(&missing));
    assert!(
        text(&missing).contains("does not exist"),
        "{}",
        text(&missing)
    );
}
