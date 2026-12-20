//! Background runs of a spec (ADR yufv): `spec run --background` starts the same command as a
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
    /// The batch of its runs, once the job has begun it; `None` for a job that never wrote one.
    pub batch: Option<String>,
    /// How many of its runs completed, and did not, counted from the store by the batch; `None`
    /// until counted, and for a job with no batch.
    pub completed: Option<usize>,
    pub not_completed: Option<usize>,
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
            "batch": self.batch,
            "completed": self.completed,
            "not_completed": self.not_completed,
        })
    }
}

/// A new batch (the core's rule), with entropy read from this process: the clock's nanoseconds and
/// the process id, so two batches started in one millisecond differ.
pub fn new_batch(now_ms: i64) -> ledgerbook::workflow::Batch {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let entropy = u64::from(nanos) ^ u64::from(std::process::id()).rotate_left(32);
    ledgerbook::workflow::new_batch(now_ms, entropy)
}

/// Starts `ledgerbook --db STORE spec run FILE --cell NAME...` as a process of its own, detached
/// from this terminal, its output in `DIR/<id>.log`, and writes `DIR/<id>.json`. A job is this
/// command starting itself, not a measured program, so it is not started through the program port,
/// whose programs end with the process that started them (ADR yufv).
pub fn start(dir: &Path, store: &Path, spec: &Path, cells: &[String]) -> Result<Job, CliError> {
    fs::create_dir_all(dir).map_err(CliError::DataDir)?;
    let started_ms = crate::now_ms()?;
    let id = format!("{}-{}", new_batch(started_ms).id, std::process::id());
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
        .args(cells.iter().flat_map(|name| ["--cell", name.as_str()]))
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
        batch: None,
        completed: None,
        not_completed: None,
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

/// In a background job, writes `<id>.batch` with the batch its runs are recorded in, so `status`
/// counts them from the store, not from the log's words.
pub fn note_batch(batch: &str) {
    let Ok(id) = std::env::var(JOB_VARIABLE) else {
        return;
    };
    let Ok(record) = find_record(&id) else {
        return;
    };
    let _ = fs::write(record.with_extension("batch"), batch);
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

/// The jobs in `dir`, the newest first: at most `limit` of them, or every one.
pub fn list(dir: &Path, limit: Option<usize>) -> Result<Vec<Job>, CliError> {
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
    // An id starts with the time it was started, in UTC, so the order of names is that of time.
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.truncate(limit.unwrap_or(usize::MAX));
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
        batch: fs::read_to_string(record.with_extension("batch"))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|batch| !batch.is_empty()),
        completed: None,
        not_completed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_of_this_process_names_the_time_in_utc_and_a_suffix() {
        // 2026-12-06 15:30:12 UTC.
        let batch = new_batch(1_796_571_012_000).id;
        assert!(batch.starts_with("20261206T153012-"), "{batch}");
        assert_eq!(batch.len(), "20261206T153012-0000".len());
    }

    fn write_job(dir: &Path, id: &str, log: &str) {
        fs::write(
            dir.join(format!("{id}.json")),
            json!({"spec": "/s.toml", "started_ms": 5}).to_string(),
        )
        .unwrap();
        fs::write(dir.join(format!("{id}.log")), log).unwrap();
    }

    #[test]
    fn a_job_is_read_from_its_record_log_batch_and_done_file() {
        let dir = tempfile::tempdir().unwrap();
        let id = "20261206T153012-4f2a-1";
        write_job(
            dir.path(),
            id,
            "batch x\ncell 1/1 run 1/2: completed recorded as 1\ncell 1/1 run 2/2: not completed (exit code 1) recorded as 2\n",
        );
        let job = read(dir.path(), id).unwrap();
        // The log is progress for a person: the runs are counted from the store, by the batch.
        assert_eq!((job.batch.as_deref(), job.exit), (None, None));
        assert_eq!((job.completed, job.not_completed), (None, None));
        assert!(job.last.unwrap().contains("not completed"));
        fs::write(
            dir.path().join(format!("{id}.batch")),
            "20261206T153012-77aa\n",
        )
        .unwrap();
        fs::write(dir.path().join(format!("{id}.done")), "0").unwrap();
        let job = read(dir.path(), id).unwrap();
        assert_eq!(job.batch.as_deref(), Some("20261206T153012-77aa"));
        assert_eq!(job.exit, Some(0));
        assert_eq!(list(dir.path(), None).unwrap().len(), 1);
        assert!(matches!(
            read(dir.path(), "../x"),
            Err(CliError::NoSuchJob(_))
        ));
        assert!(matches!(
            read(dir.path(), "nope"),
            Err(CliError::NoSuchJob(_))
        ));
    }

    #[test]
    fn jobs_are_listed_newest_first_and_a_limit_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        for id in [
            "20261206T153012-aaaa-1",
            "20261208T090000-cccc-3",
            "20261207T120000-bbbb-2",
        ] {
            write_job(dir.path(), id, "");
        }
        let ids = |jobs: Vec<Job>| jobs.into_iter().map(|j| j.id).collect::<Vec<_>>();
        assert_eq!(
            ids(list(dir.path(), None).unwrap()),
            [
                "20261208T090000-cccc-3",
                "20261207T120000-bbbb-2",
                "20261206T153012-aaaa-1"
            ]
        );
        assert_eq!(
            ids(list(dir.path(), Some(2)).unwrap()),
            ["20261208T090000-cccc-3", "20261207T120000-bbbb-2"]
        );
    }
}
