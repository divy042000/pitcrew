//! Jobs, kept in SQLite so several pitcrew processes can share them.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pitcrew_core::quota::Window;
use pitcrew_core::{Job, JobStatus, LedgerEntry, TransitionError};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use ulid::Ulid;

/// One SQL script per schema version, applied in order.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE jobs (
    id         TEXT PRIMARY KEY,
    card_id    TEXT NOT NULL,
    status     TEXT NOT NULL,
    data       TEXT NOT NULL
);
CREATE INDEX jobs_card ON jobs(card_id);
CREATE INDEX jobs_status ON jobs(status);",
    "CREATE TABLE ledger (
    job_id     TEXT PRIMARY KEY,
    data       TEXT NOT NULL
);",
    "CREATE TABLE windows (
    cli        TEXT PRIMARY KEY,
    data       TEXT NOT NULL
);",
    "CREATE TABLE queue (
    card_id    TEXT PRIMARY KEY,
    role       TEXT NOT NULL,
    added_ms   INTEGER NOT NULL
);",
];

/// Why a database operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite reported an error.
    #[error("job database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A stored job couldn't be read or written.
    #[error("job database holds unreadable data: {0}")]
    Json(#[from] serde_json::Error),
    /// The database was written by a newer pitcrew.
    #[error(
        "job database is version {found}, but this pitcrew reads up to {supported}; update pitcrew"
    )]
    TooNew {
        /// Version in the file.
        found: u32,
        /// Newest version this build knows.
        supported: u32,
    },
    /// No job has this id.
    #[error("no job with id {0}")]
    NotFound(Ulid),
    /// The job lifecycle doesn't allow the change.
    #[error(transparent)]
    Transition(#[from] TransitionError),
}

/// Which jobs to list. Empty fields match everything.
#[derive(Debug, Clone, Default)]
pub struct JobFilter {
    /// Only this card.
    pub card_id: Option<String>,
    /// Only this status.
    pub status: Option<JobStatus>,
}

/// The job database.
#[derive(Debug)]
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Opens the database, creating and upgrading it as needed.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic elsewhere can't leave SQLite half-written, so keep going.
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a new job.
    pub fn insert(&self, job: &Job) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO jobs (id, card_id, status, data) VALUES (?1, ?2, ?3, ?4)",
            params![
                job.id.to_string(),
                job.card_id,
                job.status.as_str(),
                serde_json::to_string(job)?
            ],
        )?;
        Ok(())
    }

    /// Reads one job.
    pub fn get(&self, id: Ulid) -> Result<Job, StoreError> {
        read(&self.conn(), id)
    }

    /// Lists jobs, oldest first.
    pub fn list(&self, filter: &JobFilter) -> Result<Vec<Job>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT data FROM jobs
             WHERE (?1 IS NULL OR card_id = ?1) AND (?2 IS NULL OR status = ?2)
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            params![filter.card_id, filter.status.map(JobStatus::as_str)],
            |row| row.get::<_, String>(0),
        )?;
        rows.map(|data| Ok(serde_json::from_str(&data?)?)).collect()
    }

    /// Changes a job in one transaction, so two processes can't overwrite each
    /// other. `change` may move the status only along the job lifecycle.
    pub fn update(&self, id: Ulid, change: impl FnOnce(&mut Job)) -> Result<Job, StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job = read(&tx, id)?;
        let before = job.status;
        change(&mut job);
        if job.status != before && !before.can_become(job.status) {
            return Err(TransitionError {
                from: before,
                to: job.status,
            }
            .into());
        }
        tx.execute(
            "UPDATE jobs SET status = ?2, data = ?3 WHERE id = ?1",
            params![
                id.to_string(),
                job.status.as_str(),
                serde_json::to_string(&job)?
            ],
        )?;
        tx.commit()?;
        Ok(job)
    }

    /// Writes the ledger entry for an attempt, replacing any earlier one.
    pub fn record_attempt(&self, entry: &LedgerEntry) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO ledger (job_id, data) VALUES (?1, ?2)
             ON CONFLICT(job_id) DO UPDATE SET data = excluded.data",
            params![entry.job_id.to_string(), serde_json::to_string(entry)?],
        )?;
        Ok(())
    }

    /// Queues a card for a role, keeping its place if it is already queued.
    pub fn enqueue(&self, card_id: &str, role: &str, now_ms: u64) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO queue (card_id, role, added_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(card_id) DO UPDATE SET role = excluded.role",
            params![card_id, role, i64::try_from(now_ms).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// Queued cards as `(card, role)`, oldest first.
    pub fn queued(&self) -> Result<Vec<(String, String)>, StoreError> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT card_id, role FROM queue ORDER BY added_ms, card_id")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Takes a card off the queue. Returns whether it was there.
    pub fn dequeue(&self, card_id: &str) -> Result<bool, StoreError> {
        let removed = self
            .conn()
            .execute("DELETE FROM queue WHERE card_id = ?1", [card_id])?;
        Ok(removed > 0)
    }

    /// The usage window kept for a CLI.
    pub fn get_window(&self, cli: &str) -> Result<Option<Window>, StoreError> {
        let data: Option<String> = self
            .conn()
            .query_row("SELECT data FROM windows WHERE cli = ?1", [cli], |row| {
                row.get(0)
            })
            .optional()?;
        data.map(|d| Ok(serde_json::from_str(&d)?)).transpose()
    }

    /// Every kept usage window, by CLI name.
    pub fn windows(&self) -> Result<Vec<Window>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT data FROM windows ORDER BY cli")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|data| Ok(serde_json::from_str(&data?)?)).collect()
    }

    /// Keeps a CLI's usage window, replacing the earlier one.
    pub fn put_window(&self, window: &Window) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO windows (cli, data) VALUES (?1, ?2)
             ON CONFLICT(cli) DO UPDATE SET data = excluded.data",
            params![window.cli, serde_json::to_string(window)?],
        )?;
        Ok(())
    }

    /// All ledger entries, oldest attempt first.
    pub fn ledger(&self) -> Result<Vec<LedgerEntry>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT data FROM ledger ORDER BY job_id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|data| Ok(serde_json::from_str(&data?)?)).collect()
    }
}

fn read(conn: &Connection, id: Ulid) -> Result<Job, StoreError> {
    let data: Option<String> = conn
        .query_row(
            "SELECT data FROM jobs WHERE id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(serde_json::from_str(
        &data.ok_or(StoreError::NotFound(id))?,
    )?)
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: u32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let supported = u32::try_from(MIGRATIONS.len()).unwrap_or(u32::MAX);
    if found > supported {
        return Err(StoreError::TooNew { found, supported });
    }
    for script in MIGRATIONS.iter().skip(found as usize) {
        tx.execute_batch(script)?;
    }
    tx.pragma_update(None, "user_version", supported)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(dir: &tempfile::TempDir) -> Store {
        Store::open(&dir.path().join("pitcrew.db")).unwrap()
    }

    #[test]
    fn jobs_survive_reopening_and_can_be_filtered() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (Job::new("C-1", "codex", 1), Job::new("C-2", "agy", 1));
        {
            let store = open(&dir);
            store.insert(&a).unwrap();
            store.insert(&b).unwrap();
            store
                .update(a.id, |j| j.status = JobStatus::Running)
                .unwrap();
        }
        let store = open(&dir);
        assert_eq!(store.get(a.id).unwrap().status, JobStatus::Running);
        assert_eq!(store.list(&JobFilter::default()).unwrap().len(), 2);
        let queued = JobFilter {
            status: Some(JobStatus::Queued),
            card_id: None,
        };
        assert_eq!(store.list(&queued).unwrap(), [b]);
    }

    #[test]
    fn a_forbidden_status_change_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        let job = Job::new("C-1", "codex", 1);
        store.insert(&job).unwrap();
        let err = store
            .update(job.id, |j| j.status = JobStatus::Merged)
            .unwrap_err();
        assert!(matches!(err, StoreError::Transition(_)));
        assert_eq!(store.get(job.id).unwrap().status, JobStatus::Queued);
    }

    #[test]
    fn a_version_1_database_is_upgraded_and_keeps_its_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pitcrew.db");
        let job = Job::new("C-1", "codex", 1);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO jobs (id, card_id, status, data) VALUES (?1, 'C-1', 'queued', ?2)",
                params![job.id.to_string(), serde_json::to_string(&job).unwrap()],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get(job.id).unwrap(), job);
        assert_eq!(store.ledger().unwrap().len(), 0);
    }

    #[test]
    fn a_newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pitcrew.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::TooNew { found: 99, .. })
        ));
    }
}
