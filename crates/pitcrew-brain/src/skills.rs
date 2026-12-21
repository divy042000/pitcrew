//! Project skills stored in the brain and synced into each CLI's skills folder.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

const MAX_NAME_LEN: usize = 64;
const MAX_DESCRIPTION_LEN: usize = 1024;
const MAX_TEXT_LEN: usize = 20_000;
const MANAGED_MARKER: &str = ".pitcrew-managed";

/// A project skill stored in `<brain>/skills/<name>/SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skill {
    /// Skill identifier (matches its folder name and frontmatter `name`).
    pub name: String,
    /// Short summary from frontmatter `description`.
    pub description: String,
    /// Full `SKILL.md` contents.
    pub text: String,
}

/// Summary of what [`sync`] wrote, removed, or skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    /// Managed skill folders written or updated, relative to `root`.
    pub written: Vec<String>,
    /// Managed skill folders deleted because the skill is gone from the brain, relative to `root`.
    pub removed: Vec<String>,
    /// Targets or user-owned skill folders left untouched, relative to `root`.
    pub skipped: Vec<String>,
}

/// Why a skill operation failed.
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    /// The skill name does not follow the naming rules.
    #[error(
        "skill name `{name}` is invalid; use 1-64 lowercase letters, digits, or single hyphens (not at the start or end)"
    )]
    InvalidName {
        /// The rejected name.
        name: String,
    },
    /// The `SKILL.md` text exceeds the maximum allowed length.
    #[error("skill text is {len} chars; maximum is {MAX_TEXT_LEN} chars")]
    TooLong {
        /// Actual character count.
        len: usize,
    },
    /// Frontmatter delimiters or structure are invalid.
    #[error("skill must start with a `---` frontmatter block and close it with `---`")]
    MissingFrontmatter,
    /// A line inside frontmatter is not a single-line `key: value` entry.
    #[error("frontmatter must contain only single-line `key: value` entries")]
    InvalidFrontmatterEntry,
    /// A required frontmatter field is missing.
    #[error("skill frontmatter is missing `{field}: ...`")]
    MissingField {
        /// Name of the missing field.
        field: &'static str,
    },
    /// The frontmatter `description` is empty or too long.
    #[error("skill description must be 1 to {MAX_DESCRIPTION_LEN} chars")]
    InvalidDescription,
    /// The frontmatter `name` does not match the requested skill name.
    #[error("skill name `{expected}` does not match frontmatter name `{found}`")]
    NameMismatch {
        /// Requested skill name.
        expected: String,
        /// Name found in frontmatter.
        found: String,
    },
    /// The named skill does not exist in the brain.
    #[error("skill `{name}` does not exist in the brain")]
    NotFound {
        /// Missing skill name.
        name: String,
    },
    /// Underlying filesystem error.
    #[error("skill I/O failed: {0}")]
    Io(#[from] io::Error),
}

/// Returns `true` if `name` is 1-64 chars of `a-z`, `0-9`, and `-`,
/// not starting or ending with `-`, and containing no `--`.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    let len = name.len();
    (1..=MAX_NAME_LEN).contains(&len)
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parses `SKILL.md` frontmatter and returns `(name, description)`.
pub fn parse(text: &str) -> Result<(String, String), SkillError> {
    let char_count = text.chars().count();
    if char_count > MAX_TEXT_LEN {
        return Err(SkillError::TooLong { len: char_count });
    }

    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err(SkillError::MissingFrontmatter);
    }

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut closed = false;

    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        let Some((key, val)) = line.split_once(':') else {
            return Err(SkillError::InvalidFrontmatterEntry);
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "name" => name = Some(val.to_string()),
            "description" => description = Some(val.to_string()),
            _ => {}
        }
    }

    if !closed {
        return Err(SkillError::MissingFrontmatter);
    }

    let name = name.ok_or(SkillError::MissingField { field: "name" })?;
    if !valid_name(&name) {
        return Err(SkillError::InvalidName { name });
    }

    let description = description.ok_or(SkillError::MissingField {
        field: "description",
    })?;
    let desc_len = description.chars().count();
    if desc_len == 0 || desc_len > MAX_DESCRIPTION_LEN {
        return Err(SkillError::InvalidDescription);
    }

    Ok((name, description))
}

/// Lists all valid skills in `<brain>/skills`, sorted by name.
/// Folders that fail to parse are skipped.
#[must_use]
pub fn list(brain: &Path) -> Vec<Skill> {
    let Ok(entries) = fs::read_dir(brain.join("skills")) else {
        return Vec::new();
    };

    let mut skills = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(path.join("SKILL.md")) else {
            continue;
        };
        let Ok((name, description)) = parse(&text) else {
            continue;
        };
        skills.push(Skill {
            name,
            description,
            text,
        });
    }

    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// Validates `name` and `text`, then writes `<brain>/skills/<name>/SKILL.md` atomically.
pub fn add(brain: &Path, name: &str, text: &str) -> Result<(), SkillError> {
    if !valid_name(name) {
        return Err(SkillError::InvalidName {
            name: name.to_string(),
        });
    }
    let (fm_name, _) = parse(text)?;
    if fm_name != name {
        return Err(SkillError::NameMismatch {
            expected: name.to_string(),
            found: fm_name,
        });
    }
    crate::write_atomically(&brain.join("skills").join(name).join("SKILL.md"), text)?;
    Ok(())
}

/// Removes `<brain>/skills/<name>`, refusing invalid names and missing skills.
pub fn remove(brain: &Path, name: &str) -> Result<(), SkillError> {
    if !valid_name(name) {
        return Err(SkillError::InvalidName {
            name: name.to_string(),
        });
    }
    let dir = brain.join("skills").join(name);
    if !dir.is_dir() {
        return Err(SkillError::NotFound {
            name: name.to_string(),
        });
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

fn is_safe_relative_target(target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let path = Path::new(target);
    if path.is_absolute() {
        return false;
    }
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn join_rel(target: &str, name: &str) -> String {
    let trimmed = target.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        name.to_string()
    } else {
        format!("{trimmed}/{name}")
    }
}

fn target_dir_path(root: &Path, target: &str) -> PathBuf {
    root.join(target)
}

/// Copies brain skills into each relative target folder under `root`.
///
/// Targets that are absolute or contain `..` are skipped. Existing folders without
/// `.pitcrew-managed` belong to the user and are never modified or deleted.
/// Managed folders whose skill is no longer in `brain` are removed.
#[must_use]
pub fn sync(root: &Path, brain: &Path, targets: &[String]) -> SyncReport {
    let skills = list(brain);
    let skill_names: BTreeSet<&str> = skills.iter().map(|s| s.name.as_str()).collect();
    let mut report = SyncReport::default();

    for target in targets {
        if !is_safe_relative_target(target) {
            report.skipped.push(target.clone());
            continue;
        }

        let target_dir = target_dir_path(root, target);

        for skill in &skills {
            let skill_dir = target_dir.join(&skill.name);
            let marker = skill_dir.join(MANAGED_MARKER);
            let rel = join_rel(target, &skill.name);

            if skill_dir.exists() && !marker.exists() {
                report.skipped.push(rel);
                continue;
            }

            let write_res = crate::write_atomically(&skill_dir.join("SKILL.md"), &skill.text)
                .and_then(|()| crate::write_atomically(&marker, ""));
            if write_res.is_ok() {
                report.written.push(rel);
            } else {
                report.skipped.push(rel);
            }
        }

        if let Ok(entries) = fs::read_dir(&target_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(folder_name) = entry.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if skill_names.contains(folder_name.as_str()) {
                    continue;
                }
                if path.join(MANAGED_MARKER).exists() && fs::remove_dir_all(&path).is_ok() {
                    report.removed.push(join_rel(target, &folder_name));
                }
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_skill(name: &str, desc: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: {desc}\n---\n{body}")
    }

    #[test]
    fn valid_name_rules() {
        assert!(valid_name("a"));
        assert!(valid_name("my-skill-1"));
        assert!(valid_name(&"a".repeat(64)));

        assert!(!valid_name(""));
        assert!(!valid_name(&"a".repeat(65)));
        assert!(!valid_name("-abc"));
        assert!(!valid_name("abc-"));
        assert!(!valid_name("a--b"));
        assert!(!valid_name("MySkill"));
        assert!(!valid_name("a_b"));
        assert!(!valid_name("../escape"));
        assert!(!valid_name("a/b"));
    }

    #[test]
    fn parse_frontmatter_rules() {
        let ok = sample_skill("code-review", "Review code changes.", "# Steps\n1. Read");
        assert_eq!(
            parse(&ok).unwrap(),
            ("code-review".into(), "Review code changes.".into())
        );

        assert!(matches!(
            parse("no frontmatter"),
            Err(SkillError::MissingFrontmatter)
        ));
        assert!(matches!(
            parse("---\nname: a\ndescription: b\n"),
            Err(SkillError::MissingFrontmatter)
        ));
        assert!(matches!(
            parse("---\ndescription: b\n---\n"),
            Err(SkillError::MissingField { field: "name" })
        ));
        assert!(matches!(
            parse("---\nname: a\n---\n"),
            Err(SkillError::MissingField {
                field: "description"
            })
        ));
        assert!(matches!(
            parse("---\nname: BadName\ndescription: b\n---\n"),
            Err(SkillError::InvalidName { .. })
        ));
        assert!(matches!(
            parse("---\nname: a\ndescription:   \n---\n"),
            Err(SkillError::InvalidDescription)
        ));

        let long_desc = "x".repeat(1025);
        assert!(matches!(
            parse(&sample_skill("a", &long_desc, "")),
            Err(SkillError::InvalidDescription)
        ));

        let long_text = format!("---\nname: a\ndescription: ok\n---\n{}", "x".repeat(20_000));
        assert!(matches!(parse(&long_text), Err(SkillError::TooLong { .. })));
    }

    #[test]
    fn add_list_remove_and_path_escape_refused() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path();

        let alpha = sample_skill("alpha", "First skill", "body a");
        let beta = sample_skill("beta", "Second skill", "body b");

        add(brain, "beta", &beta).unwrap();
        add(brain, "alpha", &alpha).unwrap();

        // Bad folder in skills dir should be skipped by list.
        fs::create_dir_all(brain.join("skills/broken")).unwrap();
        fs::write(brain.join("skills/broken/SKILL.md"), "not valid").unwrap();

        let listed = list(brain);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].name, "alpha");
        assert_eq!(listed[1].name, "beta");

        // Mismatched name refused.
        assert!(matches!(
            add(brain, "gamma", &alpha),
            Err(SkillError::NameMismatch { .. })
        ));

        // Path escape refused on add and remove.
        assert!(matches!(
            add(brain, "../evil", &alpha),
            Err(SkillError::InvalidName { .. })
        ));
        assert!(matches!(
            remove(brain, "../evil"),
            Err(SkillError::InvalidName { .. })
        ));

        // Missing skill refused on remove.
        assert!(matches!(
            remove(brain, "missing"),
            Err(SkillError::NotFound { .. })
        ));

        remove(brain, "alpha").unwrap();
        assert_eq!(list(brain).len(), 1);
        assert!(!brain.join("skills/alpha").exists());
    }

    #[test]
    fn sync_writes_removes_managed_and_preserves_user_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let brain = dir.path().join("brain");
        fs::create_dir_all(&root).unwrap();

        let s1 = sample_skill("one", "Skill one", "content 1");
        let s2 = sample_skill("two", "Skill two", "content 2");
        add(&brain, "one", &s1).unwrap();
        add(&brain, "two", &s2).unwrap();

        // User's own folder with the same name as `two` (no marker).
        let user_two = root.join(".claude/skills/two");
        fs::create_dir_all(&user_two).unwrap();
        fs::write(user_two.join("SKILL.md"), "user custom skill").unwrap();

        // User's own folder with an unrelated name (no marker).
        let user_extra = root.join(".claude/skills/my-own");
        fs::create_dir_all(&user_extra).unwrap();
        fs::write(user_extra.join("SKILL.md"), "keep me").unwrap();

        let targets = vec![
            ".claude/skills".to_string(),
            "../escape".to_string(),
            "/abs/path".to_string(),
        ];
        let report = sync(&root, &brain, &targets);

        assert_eq!(report.written, vec![".claude/skills/one"]);
        assert_eq!(report.removed, Vec::<String>::new());
        assert_eq!(
            report.skipped,
            vec![".claude/skills/two", "../escape", "/abs/path"]
        );

        assert_eq!(
            fs::read_to_string(root.join(".claude/skills/one/SKILL.md")).unwrap(),
            s1
        );
        assert!(root.join(".claude/skills/one/.pitcrew-managed").exists());

        // User's `two` and `my-own` were untouched.
        assert_eq!(
            fs::read_to_string(user_two.join("SKILL.md")).unwrap(),
            "user custom skill"
        );
        assert!(!user_two.join(".pitcrew-managed").exists());
        assert_eq!(
            fs::read_to_string(user_extra.join("SKILL.md")).unwrap(),
            "keep me"
        );

        // Remove `one` from brain -> managed folder is removed on next sync, user folders stay.
        remove(&brain, "one").unwrap();
        let report2 = sync(&root, &brain, &[".claude/skills".to_string()]);
        assert_eq!(report2.written, Vec::<String>::new());
        assert_eq!(report2.removed, vec![".claude/skills/one"]);
        assert_eq!(report2.skipped, vec![".claude/skills/two"]);
        assert!(!root.join(".claude/skills/one").exists());
        assert_eq!(
            fs::read_to_string(user_two.join("SKILL.md")).unwrap(),
            "user custom skill"
        );
        assert_eq!(
            fs::read_to_string(user_extra.join("SKILL.md")).unwrap(),
            "keep me"
        );
    }
}
