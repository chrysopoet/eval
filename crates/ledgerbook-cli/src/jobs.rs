//! Background runs of a spec (ADR 0026): `spec run --background` starts the same command as a
//! process of its own, with its output in a log; `status` reads what the jobs left. Also the batch
//! identifier of a `spec run`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value as Json};

use crate::error::CliError;

/// The variable a background job is started with: its id, so it writes when it ends.
const JOB_VARIABLE: &str = "LEDGERBOOK_JOB";

/// The folder of jobs: beside the store, in `jobs`.
pub fn dir(store: &Path) -> PathBuf {
    store
        .parent()
        .map_or_else(|| PathBuf::from("jobs"), |parent| parent.join("jobs"))
}

/// A job as `status` shows it.
pub struct Job {
    pub id: String,
    pub spec: String,
    pub log: PathBuf,
    pub started_ms: i64,
    /// `None` while it runs; the exit code once it has ended.
    pub exit: Option<u8>,
    /// The last line of progress, if any.
    pub last: Option<String>,
    pub passed: usize,
    pub not_passed: usize,
}

impl Job {
    pub fn json(&self) -> Json {
        json!({
            "id": self.id,
            "spec": self.spec,
            "log": self.log.display().to_string(),
            "started_ms": self.started_ms,
            "state": if self.exit.is_some() { "finished" } else { "running" },
            "exit": self.exit,
            "last": self.last,
            "passed": self.passed,
            "not_passed": self.not_passed,
        })
    }
}

/// A new batch identifier and a seed for a shuffled order, from the time and the process: the date
/// and time in UTC, and four hex digits, such as `20261206T153012-4f2a`.
pub fn new_batch(now_ms: i64) -> (String, u64) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let seed = (now_ms as u64)
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(u64::from(nanos))
        ^ u64::from(std::process::id()).rotate_left(32);
    let secs = now_ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (year, month, day) = civil(days);
    let batch = format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}-{:04x}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        seed >> 48
    );
    (batch, seed)
}

/// The date of a day counted from 1970-01-01 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Starts `ledgerbook --db STORE spec run FILE` as a process of its own, detached from this
/// terminal, its output in `DIR/<id>.log`, and writes `DIR/<id>.json`. A job is this command
/// starting itself, not a measured program, so it is not started through the program port, whose
/// programs end with the process that started them (ADR 0026).
pub fn start(dir: &Path, store: &Path, spec: &Path) -> Result<Job, CliError> {
    fs::create_dir_all(dir).map_err(CliError::DataDir)?;
    let started_ms = crate::now_ms()?;
    let id = format!("{}-{}", new_batch(started_ms).0, std::process::id());
    let log = dir.join(format!("{id}.log"));
    let spec = fs::canonicalize(spec)
        .map_err(|error| CliError::SpecUnreadable(spec.display().to_string(), error))?;
    let out = fs::File::create(&log).map_err(CliError::DataDir)?;
    let err = out.try_clone().map_err(CliError::DataDir)?;
    let exe = std::env::current_exe().map_err(CliError::Io)?;
    let mut command = Command::new(exe);
    command
        .arg("--db")
        .arg(store)
        .args(["spec", "run"])
        .arg(&spec)
        .env(JOB_VARIABLE, &id)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own, so the terminal's hangup and Ctrl-C do not reach it.
        command.process_group(0);
    }
    let child = command.spawn().map_err(CliError::Io)?;
    let job = Job {
        id: id.clone(),
        spec: spec.display().to_string(),
        log,
        started_ms,
        exit: None,
        last: None,
        passed: 0,
        not_passed: 0,
    };
    let mut record = job.json();
    record["pid"] = json!(child.id());
    fs::write(dir.join(format!("{id}.json")), record.to_string()).map_err(CliError::DataDir)?;
    Ok(job)
}

/// In a background job, writes `<id>.done` with the exit code, so `status` knows it ended.
pub fn finish_if_job(code: u8) {
    let Ok(id) = std::env::var(JOB_VARIABLE) else {
        return;
    };
    let Ok(record) = find_record(&id) else {
        return;
    };
    let _ = fs::write(record.with_extension("done"), code.to_string());
}

/// The record of the job `id`, beside its log: found from the log's place, which the job's
/// standard error is.
fn find_record(id: &str) -> io::Result<PathBuf> {
    // The job's --db names the store; the jobs folder is beside it.
    let args: Vec<String> = std::env::args().collect();
    let store = args
        .windows(2)
        .find(|pair| pair[0] == "--db")
        .map(|pair| PathBuf::from(&pair[1]))
        .ok_or_else(|| io::Error::other("no --db"))?;
    Ok(dir(&store).join(format!("{id}.json")))
}

/// Every job in `dir`, the oldest first.
pub fn list(dir: &Path) -> Result<Vec<Job>, CliError> {
    let mut ids: Vec<String> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".json").map(str::to_string)
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(CliError::Io(error)),
    };
    ids.sort();
    ids.iter().map(|id| read(dir, id)).collect()
}

/// The job `id` in `dir`, or [`CliError::NoSuchJob`].
pub fn read(dir: &Path, id: &str) -> Result<Job, CliError> {
    let well_formed = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == 'T');
    let record = dir.join(format!("{id}.json"));
    if !well_formed || !record.is_file() {
        return Err(CliError::NoSuchJob(id.to_string()));
    }
    let text = fs::read_to_string(&record).map_err(CliError::Io)?;
    let value: Json =
        serde_json::from_str(&text).map_err(|_| CliError::NoSuchJob(id.to_string()))?;
    let log = dir.join(format!("{id}.log"));
    let lines = fs::read_to_string(&log).unwrap_or_default();
    let exit = fs::read_to_string(record.with_extension("done"))
        .ok()
        .and_then(|text| text.trim().parse::<u8>().ok());
    Ok(Job {
        id: id.to_string(),
        spec: value["spec"].as_str().unwrap_or_default().to_string(),
        log,
        started_ms: value["started_ms"].as_i64().unwrap_or_default(),
        exit,
        last: lines
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(str::to_string),
        passed: lines
            .lines()
            .filter(|l| l.contains(": passed recorded as"))
            .count(),
        not_passed: lines
            .lines()
            .filter(|l| l.contains(": not passed ("))
            .count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_names_the_time_in_utc_and_a_suffix() {
        // 2026-12-06 15:30:12 UTC.
        let (batch, _) = new_batch(1_796_571_012_000);
        assert!(batch.starts_with("20261206T153012-"), "{batch}");
        assert_eq!(batch.len(), "20261206T153012-0000".len());
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn a_job_is_read_from_its_record_log_and_done_file() {
        let dir = tempfile::tempdir().unwrap();
        let id = "20261206T153012-4f2a-1";
        fs::write(
            dir.path().join(format!("{id}.json")),
            json!({"spec": "/s.toml", "started_ms": 5}).to_string(),
        )
        .unwrap();
        fs::write(
            dir.path().join(format!("{id}.log")),
            "batch x\ncell 1/1 run 1/2: passed recorded as 1\ncell 1/1 run 2/2: not passed (exit code 1) recorded as 2\n",
        )
        .unwrap();
        let job = read(dir.path(), id).unwrap();
        assert_eq!((job.passed, job.not_passed, job.exit), (1, 1, None));
        assert!(job.last.unwrap().contains("not passed"));
        fs::write(dir.path().join(format!("{id}.done")), "0").unwrap();
        assert_eq!(read(dir.path(), id).unwrap().exit, Some(0));
        assert_eq!(list(dir.path()).unwrap().len(), 1);
        assert!(matches!(
            read(dir.path(), "../x"),
            Err(CliError::NoSuchJob(_))
        ));
        assert!(matches!(
            read(dir.path(), "nope"),
            Err(CliError::NoSuchJob(_))
        ));
    }
}
