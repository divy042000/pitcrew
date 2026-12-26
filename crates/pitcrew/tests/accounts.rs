//! Several accounts of one CLI work side by side, each with its own sign-in.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::fmt::Write as _;
use std::time::Duration;

use common::{card, project_with};
use pitcrew::commands;
use pitcrew_core::quota::Window;
use pitcrew_core::{Config, JobStatus};
use pitcrew_store::Store;

const WAIT: Duration = Duration::from_secs(60);
/// Succeeds only if the worker's file is there.
const CHECK: &str = "git cat-file -e HEAD:who.txt";

/// Two accounts, each a runner with its own profile folder.
fn config() -> String {
    let worker = env!("CARGO_BIN_EXE_pitcrew");
    let mut text = String::new();
    for (name, profile) in [("agy-a", "profile-a"), ("agy-b", "profile-b")] {
        write!(
            text,
            "[runners.{name}]\nenabled = true\nvendor = \"google\"\n\
             command = [{worker:?}, \"fake-worker\", \"--who\", \"AGY_PROFILE\"]\n\
             env = {{ AGY_PROFILE = \"{profile}\" }}\n"
        )
        .unwrap();
    }
    text + "[org.lead]\nkind = \"lead\"\nstaff = [\"agy-a:m\", \"agy-b:m\"]\n\
            [org.sde]\nkind = \"engineer\"\nstaff = [\"agy-a:m\", \"agy-b:m\"]\nreports_to = \"lead\"\n\
            [org.svp]\nkind = \"principal\"\nstaff = [\"claude:opus\"]\n"
}

#[tokio::test(flavor = "multi_thread")]
async fn each_account_runs_with_its_own_profile_at_the_same_time() {
    let (_dir, jobs) = project_with(&config(), commands::runners);
    jobs.create_card(&card("A-1", CHECK)).unwrap();
    jobs.create_card(&card("A-2", CHECK)).unwrap();
    let a = jobs.delegate("A-1", "agy-a", None).unwrap().id;
    let b = jobs.delegate("A-2", "agy-b", None).unwrap().id;
    for (id, who) in [(a, "profile-a"), (b, "profile-b")] {
        assert_eq!(
            jobs.wait(id, WAIT).await.unwrap().status,
            JobStatus::Succeeded
        );
        assert!(jobs.diff(id, None).unwrap().contains(&format!("+{who}")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_goes_to_the_account_that_has_room() {
    let (dir, jobs) = project_with(&config(), commands::runners);
    jobs.create_card(&card("R-1", CHECK)).unwrap();
    jobs.submit(&["R-1".to_string()], "sde").unwrap();

    // The first account is used up; the second is untouched.
    let mut window = Window::new("agy-a", 5 * 3_600_000, pitcrew_store::now_ms());
    window.limit_samples = vec![100_000.0];
    window.used = 99_000.0;
    Store::open(&dir.path().join(".pitcrew/pitcrew.db"))
        .unwrap()
        .put_window(&window)
        .unwrap();
    assert_eq!(jobs.tick().unwrap(), 1);
    let job = jobs.list(&pitcrew_store::JobFilter::default()).unwrap();
    assert_eq!(job.len(), 1);
    assert_eq!(job[0].cli, "agy-b");
}

#[test]
fn a_secret_cannot_be_put_in_the_env() {
    let text = "[runners.x]\ncommand = [\"x\"]\nenv = { MY_API_KEY = \"abc\" }\n";
    let error = Config::from_toml(text).unwrap_err().to_string();
    assert!(error.contains("runners.x.env.MY_API_KEY"), "{error}");
    let text = "[runners.x]\ncommand = [\"x\"]\nenv = { PATH = \"/tmp\" }\n";
    assert!(Config::from_toml(text).is_err());
}

#[test]
fn two_runners_with_one_profile_are_called_out() {
    let text = "[runners.a]\nenabled = true\ncommand = [\"x\"]\nenv = { P = \"1\" }\n\
                [runners.b]\nenabled = true\ncommand = [\"x\"]\nenv = { P = \"1\" }\n";
    let loaded = Config::from_toml(text).unwrap();
    assert!(
        loaded.warnings.iter().any(|w| w.contains("one account")),
        "{:?}",
        loaded.warnings
    );
    let different = text.replacen("\"1\"", "\"2\"", 1);
    assert_eq!(Config::from_toml(&different).unwrap().warnings.len(), 0);
}

/// Codex as the hub, Antigravity accounts as workers, no Claude.
fn without_claude(lead: &str) -> String {
    format!(
        "hub = \"codex\"\n\
         [runners.agy-a]\nenabled = true\nvendor = \"google\"\ncommand = [\"w\"]\nenv = {{ P = \"a\" }}\n\
         [runners.agy-b]\nenabled = true\nvendor = \"google\"\ncommand = [\"w\"]\nenv = {{ P = \"b\" }}\n\
         [org.cto]\nkind = \"principal\"\nstaff = [\"codex:big\"]\n\
         [org.lead]\nkind = \"lead\"\nstaff = [\"{lead}\"]\n\
         [org.sde]\nkind = \"engineer\"\nstaff = [\"agy-a:flash\", \"agy-b:flash\"]\nreports_to = \"lead\"\n"
    )
}

#[test]
fn claude_is_not_needed_anywhere() {
    let loaded = Config::from_toml(&without_claude("codex:mid")).unwrap();
    let workers = loaded.config.workers();
    assert!(!workers.contains(&"claude".to_string()), "{workers:?}");
    assert!(workers.contains(&"agy-a".to_string()) && workers.contains(&"agy-b".to_string()));
    assert_eq!(loaded.config.vendor("agy-b"), "google");
    // A Codex lead reviewing Google engineers is an independent check.
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn two_accounts_of_one_vendor_are_not_an_independent_check() {
    let loaded = Config::from_toml(&without_claude("agy-a:pro")).unwrap();
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.contains("org.lead") && w.contains("independent")),
        "{:?}",
        loaded.warnings
    );
}

#[test]
fn an_antigravity_account_is_a_runner_with_the_agy_driver() {
    let text = "[runners.agy-work]\nenabled = true\ndriver = \"agy\"\npath = \"/a/agy\"\nenv = { P = \"w\" }\n\
                [runners.agy-home]\nenabled = true\ndriver = \"agy\"\npath = \"/a/agy\"\nenv = { P = \"h\" }\n";
    let loaded = Config::from_toml(text).unwrap();
    assert_eq!(
        loaded.config.vendor("agy-work"),
        "google",
        "no vendor line needed"
    );
    assert!(loaded.config.workers().contains(&"agy-home".to_string()));
    assert_eq!(loaded.warnings.len(), 0, "{:?}", loaded.warnings);
    let runners = commands::runners(&loaded.config);
    let names: Vec<&str> = runners.iter().map(|r| r.name()).collect();
    // The built-in agy is on by default too.
    assert!(
        names.contains(&"agy-work") && names.contains(&"agy-home") && names.contains(&"agy"),
        "{names:?}"
    );
    // The same path and env twice is one account.
    let same = text.replace("\"h\"", "\"w\"");
    assert!(
        Config::from_toml(&same)
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.contains("one account"))
    );
    // Only a built-in CLI can be a driver, and not under a built-in name.
    let codex = Config::from_toml("[runners.work]\nenabled = true\ndriver = \"codex\"\n");
    assert_eq!(codex.unwrap().config.vendor("work"), "openai");
    assert!(Config::from_toml("[runners.x]\ndriver = \"other\"\n").is_err());
    assert!(Config::from_toml("[runners.codex]\ndriver = \"agy\"\n").is_err());
}
