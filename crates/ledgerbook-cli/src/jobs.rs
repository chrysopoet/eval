//! Background runs of a spec (ADR yufv): `spec run --background` starts the same command as a
//! process of its own, with its output in a log; `status` reads what the jobs left. Also the batch
//! identifier of a `spec run`.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

use crate::error::CliError;

const HANDOFF: Duration = Duration::from_secs(15);
const TAIL: u64 = 8192;

/// Jobs belong to one canonical database, even when two databases share a folder.
pub fn dir(store: &Path) -> PathBuf {
    let mut name = store.as_os_str().to_os_string();
    name.push(".jobs");
    PathBuf::from(name)
}

/// A job as `status` shows it.
pub struct Job {
    pub id: String,
    pub state: &'static str,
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
    pub fn recovery(&self) -> &'static str {
        match self.state {
            "interrupted" | "unknown" => {
                "Inspect the log and list the recorded batch. Retry only missing cells."
            }
            "finished" if self.exit != Some(0) => {
                "Inspect failed runs and the log before retrying missing cells."
            }
            "active" | "starting" => "Follow with ledgerbook status JOB.",
            _ => "Inspect the recorded batch.",
        }
    }

    pub fn json(&self) -> Json {
        json!({
            "id": self.id,
            "spec": self.spec,
            "log": self.log.display().to_string(),
            "started_ms": self.started_ms,
            "state": self.state,
            "recovery": self.recovery(),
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

fn publish(path: &Path, text: &str) -> io::Result<()> {
    let pending = path.with_added_extension("pending");
    let mut file = fs::File::create_new(&pending)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(pending, path)
}

fn pause(start: Instant) -> Result<(), CliError> {
    if start.elapsed() >= HANDOFF {
        return Err(CliError::Io(io::Error::new(
            io::ErrorKind::TimedOut,
            "background job handoff expired",
        )));
    }
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}

fn identity(store: &Path, spec: &Path, cells: &[String], hash: &str, workspace: bool) -> Json {
    json!({"store":store,"spec":spec,"cells":cells,"revision":hash,"workspace":workspace})
}

/// Keep the launcher hold until a worker has the same store and acknowledges its own hold.
pub fn start(
    store: &Path,
    spec: &Path,
    cells: &[String],
    hash: &str,
    workspace: bool,
) -> Result<Job, CliError> {
    let store = fs::canonicalize(store)?;
    let dir = dir(&store);
    fs::create_dir_all(&dir).map_err(CliError::DataDir)?;
    let started_ms = crate::now_ms()?;
    let id = format!("{}-{}", new_batch(started_ms).id, std::process::id());
    let record = dir.join(format!("{id}.json"));
    let launch = fs::File::create_new(record.with_extension("launch"))?;
    launch.lock()?;
    let log = record.with_extension("log");
    let out = fs::File::create_new(&log)?;
    let err = out.try_clone()?;
    let spec = fs::canonicalize(spec)?;
    let job = Job {
        id: id.clone(),
        state: "starting",
        spec: spec.display().to_string(),
        log,
        started_ms,
        exit: None,
        last: None,
        batch: None,
        completed: None,
        not_completed: None,
    };
    let mut document = job.json();
    document["identity"] = identity(&store, &spec, cells, hash, workspace);
    publish(&record, &document.to_string())?;
    let mut command = Command::new(std::env::current_exe()?);
    if !workspace {
        command.arg("--db").arg(&store);
    }
    command
        .args(["spec", "run"])
        .arg(spec)
        .args(["--worker-id", &id])
        .args(cells.iter().flat_map(|name| ["--cell", name.as_str()]))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|error| {
        CliError::Io(io::Error::new(
            error.kind(),
            format!("job {id} failed to start: {error}"),
        ))
    })?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(CliError::Io(io::Error::other(format!(
                "job {id} failed before handoff ({status}). See {}",
                job.log.display()
            ))));
        }
        if record.with_extension("ready").try_exists()? {
            break;
        }
        pause(started)?;
    }
    publish(&record.with_extension("go"), "confirmed")?;
    Ok(Job {
        state: "active",
        ..job
    })
}

/// The live file lock identifies this worker even if the OS later reuses its PID.
pub struct Worker {
    record: PathBuf,
    _live: fs::File,
}

impl Worker {
    pub fn acquire(
        id: &str,
        store: &Path,
        spec: &Path,
        cells: &[String],
        hash: &str,
        workspace: bool,
    ) -> Result<Self, CliError> {
        if !valid_id(id) {
            return Err(CliError::NoSuchJob(id.into()));
        }
        let store = fs::canonicalize(store)?;
        let record = dir(&store).join(format!("{id}.json"));
        let doc: Json = serde_json::from_slice(&fs::read(&record)?)
            .map_err(|_| CliError::NoSuchJob(id.into()))?;
        if doc["identity"] != identity(&store, &fs::canonicalize(spec)?, cells, hash, workspace)
            || !locked(&record.with_extension("launch"))?
        {
            return Err(CliError::Usage(
                "background spec, store or selection changed before handoff".into(),
            ));
        }
        let live = fs::File::create_new(record.with_extension("live"))?;
        live.lock()?;
        publish(
            &record.with_extension("ready"),
            &std::process::id().to_string(),
        )?;
        let started = Instant::now();
        while !record.with_extension("go").try_exists()? {
            if !locked(&record.with_extension("launch"))?
                && !record.with_extension("go").try_exists()?
            {
                return Err(CliError::Usage(
                    "launcher left before confirming handoff".into(),
                ));
            }
            pause(started)?;
        }
        Ok(Self {
            record,
            _live: live,
        })
    }

    pub fn batch(&self, batch: &str) -> io::Result<()> {
        publish(&self.record.with_extension("batch"), batch)
    }
    pub fn finish(&self, code: u8) -> io::Result<()> {
        publish(&self.record.with_extension("done"), &code.to_string())
    }
}

fn locked(file: &Path) -> io::Result<bool> {
    let handle = match fs::File::open(file) {
        Ok(handle) => handle,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match handle.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn tail(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    Some(if len > TAIL && text.starts_with(line) {
        format!("…{line}")
    } else {
        line.into()
    })
}

/// The jobs in `dir`, the newest first: at most `limit` of them, or every one.
pub fn list(dir: &Path, limit: Option<usize>) -> Result<Vec<Job>, CliError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut jobs = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| valid_id(s))
            {
                jobs.push(metadata(dir, id));
            }
        }
    }
    jobs.sort_by(|a, b| (b.started_ms, &b.id).cmp(&(a.started_ms, &a.id)));
    jobs.truncate(limit.unwrap_or(usize::MAX));
    for job in &mut jobs {
        job.last = tail(&job.log);
    }
    Ok(jobs)
}

/// The job `id` in `dir`, or [`CliError::NoSuchJob`].
pub fn read(dir: &Path, id: &str) -> Result<Job, CliError> {
    if !valid_id(id) || !dir.join(format!("{id}.json")).is_file() {
        return Err(CliError::NoSuchJob(id.into()));
    }
    let mut job = metadata(dir, id);
    job.last = tail(&job.log);
    Ok(job)
}

fn metadata(dir: &Path, id: &str) -> Job {
    let record = dir.join(format!("{id}.json"));
    let value: Json = fs::read(&record)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let live = locked(&record.with_extension("live"));
    let launch = locked(&record.with_extension("launch"));
    let done = fs::read_to_string(record.with_extension("done"));
    let exit = done.as_ref().ok().and_then(|s| s.trim().parse::<u8>().ok());
    let valid = value["spec"].is_string() && value["started_ms"].is_i64();
    let state = if !valid {
        "unknown"
    } else if exit.is_some() {
        "finished"
    } else if !matches!(done,Err(ref e) if e.kind()==io::ErrorKind::NotFound) {
        "unknown"
    } else {
        match (live, launch) {
            (Ok(true), _) if record.with_extension("go").is_file() => "active",
            (Ok(true), _) | (_, Ok(true)) => "starting",
            (Ok(false), Ok(false)) if value["identity"].is_object() => "interrupted",
            _ => "unknown",
        }
    };
    Job {
        id: id.into(),
        state,
        spec: value["spec"].as_str().unwrap_or("?").into(),
        log: record.with_extension("log"),
        started_ms: value["started_ms"].as_i64().unwrap_or_default(),
        exit,
        last: None,
        batch: fs::read_to_string(record.with_extension("batch"))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        completed: None,
        not_completed: None,
    }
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
    fn incomplete_records_locks_and_tail_limits_are_independent() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path();
        write_job(dir, "z", "old");
        write_job(dir, "a", &format!("{}\npartial", "a".repeat(9000)));
        let record = dir.join("a.json");
        fs::write(
            &record,
            json!({"identity":{},"started_ms":6,"spec":"a","pid":std::process::id()}).to_string(),
        )
        .unwrap();
        fs::write(dir.join("broken.json"), "{").unwrap();
        let all = list(dir, None).unwrap();
        assert_eq!(all[0].id, "a");
        assert_eq!(all[0].last.as_deref(), Some("partial"));
        assert_eq!(all[0].state, "interrupted");
        assert_eq!(all[2].state, "unknown");
        assert!(all[2].last.is_none());
        let live = fs::File::create_new(record.with_extension("live")).unwrap();
        live.lock().unwrap();
        assert_eq!(read(dir, "a").unwrap().state, "starting");
        publish(&record.with_extension("go"), "confirmed").unwrap();
        assert_eq!(read(dir, "a").unwrap().state, "active");
        drop(live);
        assert_eq!(read(dir, "a").unwrap().state, "interrupted");
        fs::write(record.with_extension("log"), "x".repeat(90000)).unwrap();
        assert!(tail(&record.with_extension("log")).unwrap().len() < 8200);
    }

    #[test]
    fn changed_input_and_failed_publication_never_authorize_execution() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let store = root.join("one.db");
        let spec = root.join("one.toml");
        fs::write(&store, "").unwrap();
        fs::write(&spec, "").unwrap();
        let folder = dir(&store);
        fs::create_dir(&folder).unwrap();
        let record = folder.join("x.json");
        let launch = fs::File::create_new(record.with_extension("launch")).unwrap();
        launch.lock().unwrap();
        publish(
            &record,
            &json!({"identity":identity(&store,&spec,&[],"first",false)}).to_string(),
        )
        .unwrap();
        assert!(Worker::acquire("x", &store, &spec, &[], "second", false).is_err());
        assert!(Worker::acquire("x", &store, &spec, &["other".into()], "first", false).is_err());
        assert!(!record.with_extension("ready").exists());
        fs::create_dir(record.with_extension("ready.pending")).unwrap();
        assert!(Worker::acquire("x", &store, &spec, &[], "first", false).is_err());
        assert!(!record.with_extension("go").exists());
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
