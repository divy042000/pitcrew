//! The run log: one JSON object per line, one file per day, append-only.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ulid::Ulid;

/// The record format version.
const RECORD_VERSION: u32 = 1;
const DAY_MS: u64 = 86_400_000;

/// Why the log couldn't be written or read.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// A file operation failed.
    #[error("run log: {0}")]
    Io(#[from] std::io::Error),
    /// A record couldn't be turned into JSON.
    #[error("run log: {0}")]
    Json(#[from] serde_json::Error),
}

/// One thing that happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Format version.
    pub v: u32,
    /// Milliseconds since the Unix epoch.
    pub ts_ms: u64,
    /// The job it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<Ulid>,
    /// The card it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    /// What kind of record, such as `event` or `status`.
    pub kind: String,
    /// The details.
    pub data: Value,
}

impl Record {
    /// A record stamped with the current time.
    #[must_use]
    pub fn new(kind: impl Into<String>, data: Value) -> Self {
        Self {
            v: RECORD_VERSION,
            ts_ms: now_ms(),
            job_id: None,
            card_id: None,
            kind: kind.into(),
            data,
        }
    }

    /// Attaches a job and its card.
    #[must_use]
    pub fn for_job(mut self, job_id: Ulid, card_id: impl Into<String>) -> Self {
        self.job_id = Some(job_id);
        self.card_id = Some(card_id.into());
        self
    }
}

/// Which records to read. Empty fields match everything.
#[derive(Debug, Clone, Default)]
pub struct LogFilter {
    /// Only this job.
    pub job_id: Option<Ulid>,
    /// Only this card.
    pub card_id: Option<String>,
    /// Only records at or after this time.
    pub since_ms: Option<u64>,
}

/// The result of reading the log.
#[derive(Debug, Default)]
pub struct ReadLog {
    /// Matching records, oldest file first.
    pub records: Vec<Record>,
    /// Lines that couldn't be parsed, for example after a crash.
    pub skipped: usize,
}

/// The log folder.
#[derive(Debug, Clone)]
pub struct RunLog {
    dir: PathBuf,
}

impl RunLog {
    /// Uses `dir`, creating it if needed.
    pub fn open(dir: &Path) -> Result<Self, LogError> {
        fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    /// Appends one record. A file lock keeps lines from other threads and
    /// processes from mixing.
    pub fn append(&self, record: &Record) -> Result<(), LogError> {
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(self.dir.join(format!("{}.jsonl", date(record.ts_ms))))?;
        file.lock()?;
        let written = (&file).write_all(&line);
        File::unlock(&file)?;
        Ok(written?)
    }

    /// Reads matching records.
    pub fn read(&self, filter: &LogFilter) -> Result<ReadLog, LogError> {
        let mut files: Vec<PathBuf> = fs::read_dir(&self.dir)?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .collect();
        files.sort();
        let mut out = ReadLog::default();
        for path in files {
            let file = File::open(path)?;
            // Waits for a writer to finish its line. The lock ends with the file.
            file.lock_shared()?;
            for line in BufReader::new(file).split(b'\n') {
                let line = line?;
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_slice::<Record>(&line) {
                    Ok(r) if filter.matches(&r) => out.records.push(r),
                    Ok(_) => {}
                    Err(_) => out.skipped += 1,
                }
            }
        }
        Ok(out)
    }
}

impl LogFilter {
    fn matches(&self, r: &Record) -> bool {
        self.job_id.is_none_or(|id| r.job_id == Some(id))
            && self
                .card_id
                .as_ref()
                .is_none_or(|c| r.card_id.as_ref() == Some(c))
            && self.since_ms.is_none_or(|t| r.ts_ms >= t)
    }
}

/// Milliseconds since the Unix epoch.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The UTC date of a timestamp as `YYYY-MM-DD`
/// (Howard Hinnant's days-to-civil algorithm, for dates after 1970).
fn date(ts_ms: u64) -> String {
    let z = ts_ms / DAY_MS + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dates_are_right_around_leap_days() {
        for (ms, want) in [
            (0, "1970-01-01"),
            (951_782_400_000, "2000-02-29"),
            (1_735_689_599_999, "2024-12-31"),
            (1_735_689_600_000, "2025-01-01"),
        ] {
            assert_eq!(date(ms), want);
        }
    }

    #[test]
    fn reading_waits_for_a_writer_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::open(dir.path()).unwrap();
        std::thread::scope(|s| {
            let writer = log.clone();
            s.spawn(move || {
                for _ in 0..200 {
                    writer
                        .append(&Record::new("event", json!({"pad": "x".repeat(20_000)})))
                        .unwrap();
                }
            });
            for _ in 0..50 {
                assert_eq!(log.read(&LogFilter::default()).unwrap().skipped, 0);
            }
        });
    }

    #[test]
    fn concurrent_writers_lose_and_mix_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::open(dir.path()).unwrap();
        std::thread::scope(|s| {
            for w in 0..4 {
                let log = log.clone();
                s.spawn(move || {
                    for i in 0..100 {
                        let data = json!({"w": w, "i": i, "pad": "x".repeat(20_000)});
                        log.append(&Record::new("event", data)).unwrap();
                    }
                });
            }
        });
        let read = log.read(&LogFilter::default()).unwrap();
        assert_eq!((read.records.len(), read.skipped), (400, 0));
    }

    #[test]
    fn filters_and_broken_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::open(dir.path()).unwrap();
        let id = Ulid::generate();
        log.append(&Record::new("status", json!({})).for_job(id, "C-1"))
            .unwrap();
        log.append(&Record::new("status", json!({}))).unwrap();
        fs::write(dir.path().join("2000-01-01.jsonl"), "{half a rec\n").unwrap();
        let read = log
            .read(&LogFilter {
                card_id: Some("C-1".into()),
                ..LogFilter::default()
            })
            .unwrap();
        assert_eq!((read.records.len(), read.skipped), (1, 1));
        assert_eq!(read.records[0].job_id, Some(id));
    }
}
