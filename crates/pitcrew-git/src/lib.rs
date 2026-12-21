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
    /// A path points outside the project.
    #[error("`{0}` must be a relative path inside the project")]
    BadPath(String),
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

    /// Like [`create`](Self::create), but checks out only the folders holding
    /// `paths` (a path may be a file, which stands for its folder) and the files
    /// at the top of the project. Smaller checkouts are quicker to read and show
    /// a worker less to wander through.
    pub fn create_sparse(
        &self,
        card_id: &str,
        attempt: u32,
        paths: &[String],
    ) -> Result<Worktree, GitError> {
        if !is_valid_id(card_id) {
            return Err(GitError::BadId(card_id.to_string()));
        }
        let base = git!(&self.root, "rev-parse", "--verify", "HEAD")
            .map_err(|_| GitError::NoCommits)?
            .trim()
            .to_string();
        let folders = self.folders_for(&base, paths)?;
        let name = format!("{card_id}-{attempt}");
        let branch = format!("pitcrew/{name}");
        let path = self.root.join(WORKTREE_DIR).join(&name);
        git!(
            &self.root,
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            branch,
            path,
            base
        )?;
        let wt = Worktree { path, branch, base };
        git!(&wt.path, "sparse-checkout", "init", "--cone")?;
        if !folders.is_empty() {
            let mut args: Vec<&OsStr> = vec![OsStr::new("sparse-checkout"), OsStr::new("set")];
            args.extend(folders.iter().map(OsStr::new));
            git(&wt.path, &args)?;
        }
        git!(&wt.path, "checkout")?;
        Ok(wt)
    }

    /// Adds the folders holding `paths` to a sparse worktree.
    pub fn widen(&self, wt: &Worktree, paths: &[String]) -> Result<(), GitError> {
        let folders = self.folders_for(&wt.base, paths)?;
        if folders.is_empty() {
            return Ok(());
        }
        let mut args: Vec<&OsStr> = vec![OsStr::new("sparse-checkout"), OsStr::new("add")];
        args.extend(folders.iter().map(OsStr::new));
        git(&wt.path, &args)?;
        Ok(())
    }

    /// Makes a sparse worktree a full one.
    pub fn widen_all(&self, wt: &Worktree) -> Result<(), GitError> {
        git!(&wt.path, "sparse-checkout", "disable")?;
        Ok(())
    }

    /// The folders to check out for `paths` as they are in commit `base`: a
    /// folder stands for itself, and a file, or a path that doesn't exist yet,
    /// for the folder it is in. Files at the top need none.
    fn folders_for(&self, base: &str, paths: &[String]) -> Result<Vec<String>, GitError> {
        let mut folders: Vec<String> = Vec::new();
        for path in paths {
            let clean = path.trim().trim_end_matches('/');
            let inside = !clean.is_empty()
                && Path::new(clean)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)));
            if !inside {
                return Err(GitError::BadPath(path.clone()));
            }
            let spec = format!("{base}:{clean}");
            let is_folder =
                git!(&self.root, "cat-file", "-t", spec).is_ok_and(|kind| kind.trim() == "tree");
            let folder = if is_folder {
                Some(clean)
            } else {
                clean.rsplit_once('/').map(|(parent, _)| parent)
            };
            if let Some(folder) = folder
                && !folders.iter().any(|f| f == folder)
            {
                folders.push(folder.to_string());
            }
        }
        Ok(folders)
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

    /// The commit the user's branch is on.
    pub fn head(&self) -> Result<String, GitError> {
        Ok(git!(&self.root, "rev-parse", "HEAD")?.trim().to_string())
    }

    /// Whether `commit` is a merge commit that the user's current branch contains.
    #[must_use]
    pub fn is_merge_on_branch(&self, commit: &str) -> bool {
        git!(
            &self.root,
            "rev-parse",
            "--verify",
            "--quiet",
            format!("{commit}^2")
        )
        .is_ok()
            && git!(&self.root, "merge-base", "--is-ancestor", commit, "HEAD").is_ok()
    }

    /// What a merge commit brought in, as a unified diff against its first parent.
    pub fn merge_diff(&self, commit: &str) -> Result<String, GitError> {
        git!(&self.root, "diff", format!("{commit}^1"), commit)
    }

    /// Takes a merge back out with a new commit that undoes it. History is kept;
    /// nothing is rewritten. If it doesn't revert cleanly, nothing changes.
    pub fn revert_merge(&self, commit: &str, message: &str) -> Result<String, GitError> {
        if !git!(&self.root, "status", "--porcelain", "--untracked-files=no")?
            .trim()
            .is_empty()
        {
            return Err(GitError::DirtyTree);
        }
        let Err(error) = git!(&self.root, "revert", "-m", "1", "--no-edit", commit) else {
            // The message git writes names the commit; ours says why.
            git!(&self.root, "commit", "--amend", "-q", "-m", message)?;
            return self.head();
        };
        let conflicts: Vec<String> = git!(&self.root, "diff", "--name-only", "--diff-filter=U")?
            .lines()
            .map(ToString::to_string)
            .collect();
        // Fails harmlessly when the revert never started.
        let _ = git!(&self.root, "revert", "--abort");
        if conflicts.is_empty() {
            Err(error)
        } else {
            Err(GitError::Conflict(conflicts))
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

    /// Appends any pattern not already present to the repository's `info/exclude`.
    pub fn exclude(&self, patterns: &[String]) -> Result<(), GitError> {
        if patterns.is_empty() {
            return Ok(());
        }
        let raw = git!(&self.root, "rev-parse", "--git-path", "info/exclude")?;
        let path = PathBuf::from(raw.trim());
        let exclude_path = if path.is_absolute() {
            path
        } else {
            self.root.join(path)
        };
        if let Some(parent) = exclude_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut content = match std::fs::read_to_string(&exclude_path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let mut changed = false;
        for pattern in patterns {
            if content.lines().any(|line| line == pattern) {
                continue;
            }
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(pattern);
            content.push('\n');
            changed = true;
        }
        if changed {
            std::fs::write(&exclude_path, content)?;
        }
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
    fn a_sparse_worktree_holds_only_the_needed_folders() {
        let (dir, repo) = repo();
        let root = dir.path();
        for (folder, file) in [("src/api", "x.rs"), ("web", "y.js"), ("docs", "d.md")] {
            fs::create_dir_all(root.join(folder)).unwrap();
            fs::write(root.join(folder).join(file), "x\n").unwrap();
        }
        git!(root, "add", "-A").unwrap();
        git!(root, "commit", "-q", "-m", "more").unwrap();

        // A file stands for its folder; a top-level file needs none.
        let wt = repo
            .create_sparse("S-1", 1, &["src/api/x.rs".into(), "a.txt".into()])
            .unwrap();
        assert!(
            wt.path.join("a.txt").exists(),
            "top-level files are always there"
        );
        assert!(wt.path.join("src/api/x.rs").exists());
        assert!(!wt.path.join("web").exists());
        assert!(!wt.path.join("docs").exists());

        // Work in it commits and diffs like any other worktree.
        fs::write(wt.path.join("src/api/new.rs"), "n\n").unwrap();
        assert!(repo.commit_all(&wt, "add").unwrap());
        assert_eq!(repo.diffstat(&wt).unwrap().files, 1);

        repo.widen(&wt, &["web/y.js".into()]).unwrap();
        assert!(wt.path.join("web/y.js").exists());
        assert!(!wt.path.join("docs").exists());
        repo.widen_all(&wt).unwrap();
        assert!(wt.path.join("docs/d.md").exists());
        repo.remove(&wt).unwrap();
    }

    #[test]
    fn a_folder_path_is_kept_whole_and_bad_paths_are_refused() {
        let (dir, repo) = repo();
        fs::create_dir_all(dir.path().join("src/api")).unwrap();
        fs::write(dir.path().join("src/api/x.rs"), "x\n").unwrap();
        fs::write(dir.path().join("src/top.rs"), "x\n").unwrap();
        git!(dir.path(), "add", "-A").unwrap();
        git!(dir.path(), "commit", "-q", "-m", "more").unwrap();
        let wt = repo.create_sparse("S-2", 1, &["src/api".into()]).unwrap();
        assert!(wt.path.join("src/api/x.rs").exists());
        for bad in ["../x", "/etc/passwd", "", "a/../../b"] {
            let error = repo.create_sparse("S-3", 1, &[bad.into()]).unwrap_err();
            assert!(matches!(error, GitError::BadPath(_)), "{bad:?}");
        }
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

    #[test]
    fn exclude_appends_unique_patterns_and_ignores_in_worktrees() {
        let (dir, repo) = repo();
        let pattern = "/.claude/skills/my-skill/".to_string();
        repo.exclude(std::slice::from_ref(&pattern)).unwrap();
        // Calling again with the same pattern does not duplicate it.
        repo.exclude(std::slice::from_ref(&pattern)).unwrap();

        let exclude_rel = git!(dir.path(), "rev-parse", "--git-path", "info/exclude").unwrap();
        let exclude_path = dir.path().join(exclude_rel.trim());
        let text = fs::read_to_string(exclude_path).unwrap();
        assert_eq!(text.lines().filter(|l| *l == pattern).count(), 1);

        let wt = repo.create("E-1", 1).unwrap();
        let skill_dir = wt.path.join(".claude/skills/my-skill");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("SKILL.md"), "hello\n").unwrap();
        assert!(!repo.commit_all(&wt, "should not commit skill").unwrap());
        repo.remove(&wt).unwrap();
    }
}
