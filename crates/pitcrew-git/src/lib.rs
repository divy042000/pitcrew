//! Git worktree handling for pitcrew jobs.
//!
//! Each job runs in its own worktree on its own branch. Everything goes through
//! the user's `git` program, so their configuration and hooks apply.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use pitcrew_core::card::is_valid_id;

/// Where job worktrees live, relative to the repository root.
pub const WORKTREE_DIR: &str = ".pitcrew/worktrees";

/// Why a git operation failed.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// `git` couldn't be started.
    #[error("git could not be run ({0}); install git and make sure it is on PATH")]
    Missing(#[from] std::io::Error),
    /// The folder isn't inside a git repository.
    #[error("{0} is not inside a git repository; run `git init` there first")]
    NotARepo(PathBuf),
    /// The repository has no commit to branch from.
    #[error("the repository has no commits yet; make one first")]
    NoCommits,
    /// The card id can't be used as a branch name.
    #[error("card id `{0}` can't be used in a branch name")]
    BadId(String),
    /// Merging would mix the job's change with the user's unsaved work.
    #[error("you have uncommitted changes; commit or stash them before applying a job")]
    DirtyTree,
    /// The change doesn't merge cleanly. Nothing was changed.
    #[error("merge conflicts in: {}; the merge was undone", .0.join(", "))]
    Conflict(Vec<String>),
    /// Git reported another error.
    #[error("git {command} failed: {message}")]
    Failed {
        /// The subcommand.
        command: String,
        /// What git printed.
        message: String,
    },
}

/// A job's private copy of the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Its folder.
    pub path: PathBuf,
    /// Its branch.
    pub branch: String,
    /// The commit it started from.
    pub base: String,
}

/// The size of a change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStat {
    /// Files changed.
    pub files: u64,
    /// Lines added.
    pub insertions: u64,
    /// Lines removed.
    pub deletions: u64,
}

/// A merge made to one side, for testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    /// Where it is checked out.
    pub path: PathBuf,
    /// The merge commit.
    pub commit: String,
}

/// A git repository.
#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
}

fn git(dir: &Path, args: &[&OsStr]) -> Result<String, GitError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.longpaths=true", "-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let command = args
        .first()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut message = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if message.is_empty() {
        message = String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    Err(GitError::Failed { command, message })
}

macro_rules! git {
    ($dir:expr, $($arg:expr),+ $(,)?) => {
        git($dir, &[$(AsRef::<OsStr>::as_ref(&$arg)),+])
    };
}

impl Repo {
    /// Finds the repository containing `dir`.
    pub fn discover(dir: &Path) -> Result<Self, GitError> {
        match git!(dir, "rev-parse", "--show-toplevel") {
            Ok(root) => Ok(Self {
                root: PathBuf::from(root.trim()),
            }),
            Err(GitError::Failed { .. }) => Err(GitError::NotARepo(dir.to_path_buf())),
            Err(other) => Err(other),
        }
    }

    /// The repository's top folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Creates the worktree for one attempt at a card, from the current commit.
    pub fn create(&self, card_id: &str, attempt: u32) -> Result<Worktree, GitError> {
        if !is_valid_id(card_id) {
            return Err(GitError::BadId(card_id.to_string()));
        }
        let base = git!(&self.root, "rev-parse", "--verify", "HEAD")
            .map_err(|_| GitError::NoCommits)?
            .trim()
            .to_string();
        let name = format!("{card_id}-{attempt}");
        let branch = format!("pitcrew/{name}");
        let path = self.root.join(WORKTREE_DIR).join(&name);
        git!(&self.root, "worktree", "add", "-b", branch, path, base)?;
        Ok(Worktree { path, branch, base })
    }

    /// The commit a job branch and the current branch share, for a worktree
    /// loaded from the database.
    pub fn merge_base(&self, wt: &Worktree) -> Result<String, GitError> {
        Ok(git!(&self.root, "merge-base", "HEAD", wt.branch)?
            .trim()
            .to_string())
    }

    /// Commits whatever the worker left uncommitted. Returns whether there was
    /// anything to commit.
    pub fn commit_all(&self, wt: &Worktree, message: &str) -> Result<bool, GitError> {
        git!(&wt.path, "add", "-A")?;
        if git!(&wt.path, "status", "--porcelain")?.trim().is_empty() {
            return Ok(false);
        }
        git!(&wt.path, "commit", "-q", "-m", message)?;
        Ok(true)
    }

    /// The size of the committed change.
    pub fn diffstat(&self, wt: &Worktree) -> Result<DiffStat, GitError> {
        let out = git!(&wt.path, "diff", "--numstat", wt.base, "HEAD")?;
        let mut stat = DiffStat::default();
        for line in out.lines() {
            let mut cols = line.split('\t');
            stat.files += 1;
            // Binary files show `-` and count as zero lines.
            stat.insertions += cols.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            stat.deletions += cols.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
        Ok(stat)
    }

    /// The files the committed change touches, and whether each is removed. A
    /// rename counts as removing the old name.
    pub fn changes(&self, wt: &Worktree) -> Result<Vec<(String, bool)>, GitError> {
        let out = git!(
            &wt.path,
            "diff",
            "--name-status",
            "--no-renames",
            wt.base,
            "HEAD"
        )?;
        Ok(out
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(status, path)| (path.to_string(), status == "D"))
            .collect())
    }

    /// The committed change as a unified diff, optionally for one path.
    pub fn diff(&self, wt: &Worktree, path: Option<&str>) -> Result<String, GitError> {
        match path {
            Some(p) => git!(&wt.path, "diff", wt.base, "HEAD", "--", p),
            None => git!(&wt.path, "diff", wt.base, "HEAD"),
        }
    }

    /// Merges the job's branch into the user's current branch. On conflict the
    /// merge is undone and nothing changes.
    pub fn apply(&self, wt: &Worktree, message: &str) -> Result<(), GitError> {
        if !git!(&self.root, "status", "--porcelain", "--untracked-files=no")?
            .trim()
            .is_empty()
        {
            return Err(GitError::DirtyTree);
        }
        let Err(error) = git!(&self.root, "merge", "--no-ff", "-m", message, wt.branch) else {
            return Ok(());
        };
        let conflicts: Vec<String> = git!(&self.root, "diff", "--name-only", "--diff-filter=U")?
            .lines()
            .map(ToString::to_string)
            .collect();
        // Fails harmlessly when the merge never started.
        let _ = git!(&self.root, "merge", "--abort");
        if conflicts.is_empty() {
            Err(error)
        } else {
            Err(GitError::Conflict(conflicts))
        }
    }

    /// Merges the job's branch with the current commit in a separate copy, so
    /// the result can be tested before the user's branch moves.
    pub fn trial(&self, wt: &Worktree, message: &str) -> Result<Trial, GitError> {
        if !git!(&self.root, "status", "--porcelain", "--untracked-files=no")?
            .trim()
            .is_empty()
        {
            return Err(GitError::DirtyTree);
        }
        let name = wt.branch.rsplit('/').next().unwrap_or("job");
        let path = self.root.join(WORKTREE_DIR).join(format!("_trial-{name}"));
        git!(&self.root, "worktree", "add", "--detach", path, "HEAD")?;
        let trial = Trial {
            path,
            commit: String::new(),
        };
        let merged = git!(&trial.path, "merge", "--no-ff", "-m", message, wt.branch)
            .and_then(|_| git!(&trial.path, "rev-parse", "HEAD"));
        match merged {
            Ok(commit) => Ok(Trial {
                commit: commit.trim().to_string(),
                ..trial
            }),
            Err(error) => {
                let conflicts: Vec<String> =
                    git!(&trial.path, "diff", "--name-only", "--diff-filter=U")?
                        .lines()
                        .map(ToString::to_string)
                        .collect();
                self.discard(&trial)?;
                if conflicts.is_empty() {
                    Err(error)
                } else {
                    Err(GitError::Conflict(conflicts))
                }
            }
        }
    }

    /// Moves the user's branch to a tested merge. Refused if the branch has
    /// moved since the trial was made.
    pub fn land(&self, trial: &Trial) -> Result<(), GitError> {
        git!(&self.root, "merge", "--ff-only", trial.commit)?;
        Ok(())
    }

    /// Removes a trial copy.
    pub fn discard(&self, trial: &Trial) -> Result<(), GitError> {
        git!(&self.root, "worktree", "remove", "--force", trial.path)?;
        Ok(())
    }

    /// Deletes the worktree and its branch, including uncommitted work.
    pub fn remove(&self, wt: &Worktree) -> Result<(), GitError> {
        git!(&self.root, "worktree", "remove", "--force", wt.path)?;
        git!(&self.root, "branch", "-D", wt.branch)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A repository with one commit, in a folder whose name has a space.
    fn repo() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::Builder::new()
            .prefix("pit crew ")
            .tempdir()
            .unwrap();
        let root = dir.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.invalid"],
            &["config", "user.name", "Test"],
            &["config", "core.autocrlf", "false"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(root, &args.iter().map(OsStr::new).collect::<Vec<_>>()).unwrap();
        }
        fs::write(root.join("a.txt"), "one\n").unwrap();
        fs::write(root.join(".gitignore"), ".pitcrew/\n").unwrap();
        git!(root, "add", "-A").unwrap();
        git!(root, "commit", "-q", "-m", "init").unwrap();
        let repo = Repo::discover(root).unwrap();
        (dir, repo)
    }

    #[test]
    fn create_change_diff_apply_remove() {
        let (dir, repo) = repo();
        let wt = repo.create("C-1", 1).unwrap();
        assert!(!repo.commit_all(&wt, "nothing").unwrap());
        fs::write(wt.path.join("a.txt"), "one\ntwo\n").unwrap();
        fs::write(wt.path.join("new file.txt"), "x\n").unwrap();
        assert!(repo.commit_all(&wt, "change").unwrap());
        assert_eq!(
            repo.diffstat(&wt).unwrap(),
            DiffStat {
                files: 2,
                insertions: 2,
                deletions: 0
            }
        );
        assert!(repo.diff(&wt, Some("a.txt")).unwrap().contains("+two"));
        assert!(!repo.diff(&wt, Some("a.txt")).unwrap().contains("new file"));
        // The user's copy is untouched until the change is applied.
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "one\n"
        );
        repo.apply(&wt, "apply C-1").unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
        repo.remove(&wt).unwrap();
        assert!(!wt.path.exists());
    }

    #[test]
    fn a_conflict_is_reported_and_leaves_the_tree_as_it_was() {
        let (dir, repo) = repo();
        let wt = repo.create("C-2", 1).unwrap();
        fs::write(wt.path.join("a.txt"), "worker\n").unwrap();
        repo.commit_all(&wt, "worker").unwrap();
        fs::write(dir.path().join("a.txt"), "user\n").unwrap();
        assert!(matches!(repo.apply(&wt, "m"), Err(GitError::DirtyTree)));
        git!(dir.path(), "commit", "-q", "-am", "user").unwrap();
        let err = repo.apply(&wt, "m").unwrap_err();
        assert!(
            matches!(&err, GitError::Conflict(files) if files == &["a.txt"]),
            "{err}"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "user\n"
        );
        assert_eq!(git!(dir.path(), "status", "--porcelain").unwrap(), "");
    }

    #[test]
    fn unsafe_ids_and_non_repositories_are_refused() {
        let (_dir, repo) = repo();
        assert!(matches!(repo.create("../up", 1), Err(GitError::BadId(_))));
        let plain = tempfile::tempdir().unwrap();
        assert!(matches!(
            Repo::discover(plain.path()),
            Err(GitError::NotARepo(_))
        ));
    }
}
