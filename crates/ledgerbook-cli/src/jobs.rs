//! Background runs of a spec (ADR yufv): `spec run --background` starts the same command as a
//! process of its own, with its output in a log; `status` reads what the jobs left. Also the batch
//! identifier of a `spec run`.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

use crate::error::CliError;

const HANDOFF: Duration = Duration::from_secs(15);
const TAIL: u64 = 8192;

/// Closed enum values for `job.state` in `status` and `spec run --background` JSON.
pub const JOB_STATES: &[&str] = &["starting", "active", "finished", "interrupted", "unknown"];

#[cfg(test)]
static METADATA_IO_COUNT: AtomicU64 = AtomicU64::new(0);

/// Jobs belong to one canonical database, even when two databases share a folder.
pub fn dir(store: &Path) -> PathBuf {
    let mut name = store.as_os_str().to_os_string();
    name.push(".jobs");
    PathBuf::from(name)
}

/// A job as `status` shows it.
#[derive(Debug)]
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

/// Splitmix64 finalizer so low-bit entropy (nanos, pid, counter) avalanches into bits 48..63.
fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A new batch (the core's rule), with entropy read from this process: the clock's nanoseconds,
/// the process id, and a per-process sequence counter mixed through a 64-bit finalizer so bits
/// 48..63 vary across sub-millisecond launches.
pub fn new_batch(now_ms: i64) -> ledgerbook::workflow::Batch {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let raw = u64::from(nanos)
        ^ u64::from(std::process::id()).rotate_left(32)
        ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    ledgerbook::workflow::new_batch(now_ms, mix64(raw))
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        if !dir.exists() {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(dir)?;
            return Ok(());
        }
    }
    fs::create_dir_all(dir)
}

fn create_private_new(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn publish(path: &Path, text: &str) -> io::Result<()> {
    let pending = path.with_added_extension("pending");
    let mut file = create_private_new(&pending)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&pending);
        return Err(error);
    }
    if let Err(error) = fs::rename(&pending, path) {
        let _ = fs::remove_file(&pending);
        return Err(error);
    }
    Ok(())
}

fn pause(start: Instant, handoff: Duration) -> Result<(), CliError> {
    if start.elapsed() >= handoff {
        return Err(CliError::io(
            "background job handoff failed",
            io::Error::new(io::ErrorKind::TimedOut, "background job handoff expired"),
        ));
    }
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}

fn terminate_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Remove unpublished job metadata/handoff files so a failed launch never leaves a phantom
/// `interrupted` record in `status`. Remove `.json` first while the caller holds `.launch`.
fn cleanup_unpublished(record: &Path, launch: fs::File, remove_log: bool) {
    let _ = fs::remove_file(record);
    for ext in ["ready", "go", "live", "batch", "done"] {
        let path = record.with_extension(ext);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_added_extension("pending"));
    }
    let _ = fs::remove_file(record.with_added_extension("pending"));
    if remove_log {
        let _ = fs::remove_file(record.with_extension("log"));
    }
    drop(launch);
    let _ = fs::remove_file(record.with_extension("launch"));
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
    let exe = std::env::current_exe()
        .map_err(|e| CliError::io("could not determine ledgerbook executable path", e))?;
    start_with(store, spec, cells, hash, workspace, &exe, HANDOFF)
}

fn start_with(
    store: &Path,
    spec: &Path,
    cells: &[String],
    hash: &str,
    workspace: bool,
    exe: &Path,
    handoff: Duration,
) -> Result<Job, CliError> {
    let store = fs::canonicalize(store).map_err(|e| {
        CliError::io(
            format!("could not resolve store path {}", store.display()),
            e,
        )
    })?;
    let dir = dir(&store);
    create_private_dir(&dir).map_err(CliError::DataDir)?;
    let started_ms = crate::now_ms()?;
    let id = format!("{}-{}", new_batch(started_ms).id, std::process::id());
    let record = dir.join(format!("{id}.json"));
    let launch_path = record.with_extension("launch");
    let launch = create_private_new(&launch_path).map_err(|e| {
        CliError::io(
            format!("could not create job lock {}", launch_path.display()),
            e,
        )
    })?;
    launch.lock().map_err(|e| {
        CliError::io(
            format!("could not lock job file {}", launch_path.display()),
            e,
        )
    })?;
    let log = record.with_extension("log");
    let (out, err, spec) = match (|| -> Result<(fs::File, fs::File, PathBuf), CliError> {
        let out = create_private_new(&log)
            .map_err(|e| CliError::io(format!("could not create job log {}", log.display()), e))?;
        let err = out.try_clone().map_err(|e| {
            CliError::io(
                format!("could not duplicate job log handle {}", log.display()),
                e,
            )
        })?;
        let spec = fs::canonicalize(spec).map_err(|e| {
            CliError::io(format!("could not resolve spec path {}", spec.display()), e)
        })?;
        Ok((out, err, spec))
    })() {
        Ok(parts) => parts,
        Err(error) => {
            cleanup_unpublished(&record, launch, true);
            return Err(error);
        }
    };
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
    if let Err(error) = publish(&record, &document.to_string()) {
        drop(out);
        drop(err);
        cleanup_unpublished(&record, launch, true);
        return Err(CliError::io(
            format!("could not write job record {}", record.display()),
            error,
        ));
    }
    let mut command = Command::new(exe);
    if !workspace {
        command.arg("--db").arg(&store);
    }
    command
        .args(["spec", "run"])
        .arg(spec)
        .args(["--worker-id", &id])
        .args(cells.iter().map(|name| format!("--cell={name}")))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            cleanup_unpublished(&record, launch, true);
            return Err(CliError::io(format!("job {id} failed to start"), error));
        }
    };
    let started = Instant::now();
    let handoff_result = (|| -> Result<(), CliError> {
        loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|e| CliError::io(format!("could not check background job {id}"), e))?
            {
                return Err(CliError::io(
                    format!("job {id} failed before handoff"),
                    io::Error::other(format!("exited with {status}. See {}", job.log.display())),
                ));
            }
            if record
                .with_extension("ready")
                .try_exists()
                .map_err(|e| CliError::io(format!("could not check job readiness for {id}"), e))?
            {
                break;
            }
            pause(started, handoff)?;
        }
        publish(&record.with_extension("go"), "confirmed")
            .map_err(|e| CliError::io(format!("could not confirm job handoff for {id}"), e))?;
        Ok(())
    })();
    if let Err(error) = handoff_result {
        terminate_and_reap(&mut child);
        let log_empty = fs::metadata(&job.log).is_ok_and(|meta| meta.len() == 0);
        cleanup_unpublished(&record, launch, log_empty);
        return Err(error);
    }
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
        let store = fs::canonicalize(store).map_err(|e| {
            CliError::io(
                format!("could not resolve store path {}", store.display()),
                e,
            )
        })?;
        let record = dir(&store).join(format!("{id}.json"));
        let raw_record = fs::read(&record).map_err(|e| {
            CliError::io(format!("could not read job record {}", record.display()), e)
        })?;
        let doc: Json =
            serde_json::from_slice(&raw_record).map_err(|_| CliError::NoSuchJob(id.into()))?;
        let canonical_spec = fs::canonicalize(spec).map_err(|e| {
            CliError::io(format!("could not resolve spec path {}", spec.display()), e)
        })?;
        let launch_locked = locked(&record.with_extension("launch"))
            .map_err(|e| CliError::io(format!("could not inspect job lock for {id}"), e))?;
        if doc["identity"] != identity(&store, &canonical_spec, cells, hash, workspace)
            || !launch_locked
        {
            return Err(CliError::Usage(
                "background spec, store or selection changed before handoff".into(),
            ));
        }
        let live_path = record.with_extension("live");
        let live = create_private_new(&live_path).map_err(|e| {
            CliError::io(
                format!("could not create worker lock {}", live_path.display()),
                e,
            )
        })?;
        live.lock().map_err(|e| {
            CliError::io(
                format!("could not lock worker file {}", live_path.display()),
                e,
            )
        })?;
        publish(
            &record.with_extension("ready"),
            &std::process::id().to_string(),
        )
        .map_err(|e| CliError::io(format!("could not publish worker readiness for {id}"), e))?;
        let started = Instant::now();
        while !record
            .with_extension("go")
            .try_exists()
            .map_err(|e| CliError::io(format!("could not check job handoff for {id}"), e))?
        {
            let still_launching = locked(&record.with_extension("launch"))
                .map_err(|e| CliError::io(format!("could not inspect job lock for {id}"), e))?;
            let go_exists = record
                .with_extension("go")
                .try_exists()
                .map_err(|e| CliError::io(format!("could not check job handoff for {id}"), e))?;
            if !still_launching && !go_exists {
                return Err(CliError::Usage(
                    "launcher left before confirming handoff".into(),
                ));
            }
            pause(started, HANDOFF)?;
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
    let offset = match file.seek(SeekFrom::End(-(TAIL as i64))) {
        Ok(pos) => pos,
        Err(_) => file.seek(SeekFrom::Start(0)).ok()?,
    };
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    let truncated_start = offset > 0;
    let mut start = 0;
    if truncated_start {
        // Skip leading UTF-8 continuation bytes (10xxxxxx) if the seek landed inside a code point.
        while start < bytes.len() && (bytes[start] & 0xC0) == 0x80 {
            start += 1;
        }
    }
    let text = String::from_utf8_lossy(&bytes[start..]);
    let mut end = text.len();
    let mut found: Option<(&str, usize)> = None;
    for raw in text.rsplit('\n') {
        let line_start = end - raw.len();
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if !line.trim().is_empty() {
            found = Some((line, line_start));
            break;
        }
        end = line_start.saturating_sub(1);
    }
    let (line, line_start) = found?;
    Some(if truncated_start && line_start == 0 {
        format!("…{line}")
    } else {
        line.into()
    })
}

fn read_record_json(record: &Path) -> Json {
    fs::read(record)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Result of listing background jobs, including whether older jobs were omitted.
pub struct JobList {
    pub jobs: Vec<Job>,
    pub total: usize,
    pub truncated: bool,
}

/// The jobs in `dir`, the newest first: at most `limit` of them, or every one.
/// Lock, `.done`, `.batch`, and `.log` reads are deferred until after `truncate(limit)`.
pub fn list(dir: &Path, limit: Option<usize>) -> Result<JobList, CliError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(JobList {
                jobs: Vec::new(),
                total: 0,
                truncated: false,
            })
        }
        Err(e) => {
            return Err(CliError::io(
                format!("could not list jobs directory {}", dir.display()),
                e,
            ))
        }
    };
    let mut headers: Vec<(i64, String, Json)> = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| CliError::io(format!("could not read entry in {}", dir.display()), e))?
            .path();
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| valid_id(s))
            {
                let value = read_record_json(&path);
                let started_ms = value["started_ms"].as_i64().unwrap_or_default();
                headers.push((started_ms, id.to_owned(), value));
            }
        }
    }
    let total = headers.len();
    headers.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
    headers.truncate(limit.unwrap_or(usize::MAX));
    let truncated = total > headers.len();
    let mut jobs = Vec::with_capacity(headers.len());
    for (_, id, value) in headers {
        let mut job = metadata_from_json(dir, &id, value);
        job.last = tail(&job.log);
        jobs.push(job);
    }
    Ok(JobList {
        jobs,
        total,
        truncated,
    })
}

/// The job `id` in `dir`, or [`CliError::NoSuchJob`].
pub fn read(dir: &Path, id: &str) -> Result<Job, CliError> {
    let record = dir.join(format!("{id}.json"));
    if !valid_id(id) || !record.is_file() {
        return Err(CliError::NoSuchJob(id.into()));
    }
    let mut job = metadata_from_json(dir, id, read_record_json(&record));
    job.last = tail(&job.log);
    Ok(job)
}

fn metadata_from_json(dir: &Path, id: &str, value: Json) -> Job {
    #[cfg(test)]
    METADATA_IO_COUNT.fetch_add(1, Ordering::Relaxed);
    let record = dir.join(format!("{id}.json"));
    // Check lifecycle locks/markers in strict monotonic order: launch -> live -> done.
    // A launcher holds .launch until the worker holds .live and .go exists, and the worker holds
    // .live until .done is published, so reading in this order never observes a false gap.
    let launch = locked(&record.with_extension("launch"));
    let live = locked(&record.with_extension("live"));
    let done = fs::read_to_string(record.with_extension("done"));
    let exit = done.as_ref().ok().and_then(|s| s.trim().parse::<u8>().ok());
    let valid = value["spec"].is_string() && value["started_ms"].is_i64();
    let state = if !valid {
        "unknown"
    } else if exit.is_some() {
        "finished"
    } else if !matches!(done, Err(ref e) if e.kind() == io::ErrorKind::NotFound) {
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
        assert_eq!(list(dir.path(), None).unwrap().jobs.len(), 1);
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
        let all = list(dir, None).unwrap().jobs;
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
        let ids = |listed: JobList| listed.jobs.into_iter().map(|j| j.id).collect::<Vec<_>>();
        let all = list(dir.path(), None).unwrap();
        assert!(!all.truncated);
        assert_eq!(all.total, 3);
        assert_eq!(
            ids(all),
            [
                "20261208T090000-cccc-3",
                "20261207T120000-bbbb-2",
                "20261206T153012-aaaa-1"
            ]
        );
        let limited = list(dir.path(), Some(2)).unwrap();
        assert!(limited.truncated);
        assert_eq!(limited.total, 3);
        assert_eq!(
            ids(limited),
            ["20261208T090000-cccc-3", "20261207T120000-bbbb-2"]
        );
    }

    #[test]
    fn sub_millisecond_batches_vary_across_top_suffix_bits() {
        let now_ms = 1_796_571_012_000;
        let ids: std::collections::BTreeSet<String> =
            (0..32).map(|_| new_batch(now_ms).id).collect();
        assert!(
            ids.len() >= 30,
            "expected distinct sub-ms suffixes, got {} unique out of 32",
            ids.len()
        );
    }

    #[test]
    fn tail_handles_repeated_lines_and_multibyte_utf8_at_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let repeated = dir.path().join("repeated.log");
        fs::write(&repeated, "ok\n".repeat(4000)).unwrap();
        assert_eq!(tail(&repeated).as_deref(), Some("ok"));

        // Place a 4-byte emoji so SeekFrom::End(-8192) lands mid-character.
        for pad in 0..4 {
            let path = dir.path().join(format!("utf8-{pad}.log"));
            let content = format!("{}{}", "a".repeat(pad), "😀".repeat(3000));
            fs::write(&path, content).unwrap();
            let line = tail(&path).unwrap();
            assert!(
                !line.contains('\u{FFFD}'),
                "pad={pad}: replacement char found in tail"
            );
            assert!(line.starts_with("…😀"), "pad={pad}: unexpected prefix");
        }
    }

    #[test]
    fn list_defers_lock_and_marker_io_until_after_truncate() {
        let dir = tempfile::tempdir().unwrap();
        for i in 1..=25 {
            let id = format!("20261206T153012-a{i:03x}-{i}");
            fs::write(
                dir.path().join(format!("{id}.json")),
                json!({"spec": "/s.toml", "started_ms": i as i64}).to_string(),
            )
            .unwrap();
        }
        let before = METADATA_IO_COUNT.load(Ordering::Relaxed);
        let listed = list(dir.path(), Some(3)).unwrap();
        let after = METADATA_IO_COUNT.load(Ordering::Relaxed);
        assert_eq!(listed.jobs.len(), 3);
        assert!(listed.truncated);
        assert_eq!(listed.total, 25);
        assert_eq!(
            after - before,
            3,
            "list(limit=3) must only touch metadata locks/files for the 3 retained jobs"
        );
    }

    #[test]
    fn publish_cleans_up_pending_file_on_rename_failure_and_sets_private_mode() {
        let dir = tempfile::tempdir().unwrap();
        let target_dir = dir.path().join("cannot-replace");
        fs::create_dir(&target_dir).unwrap();
        assert!(publish(&target_dir, "hello").is_err());
        assert!(!target_dir.with_added_extension("pending").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.path().join("private.json");
            publish(&file, "{}").unwrap();
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn failed_and_timed_out_launches_leave_no_phantom_job_records() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let store = root.join("store.db");
        let spec = root.join("spec.toml");
        fs::write(&store, "").unwrap();
        fs::write(&spec, "").unwrap();
        let jobs_dir = dir(&store);

        // 1. Spawn failure (nonexistent executable).
        let missing_exe = root.join("no-such-binary");
        assert!(start_with(&store, &spec, &[], "rev", false, &missing_exe, HANDOFF).is_err());
        assert!(list(&jobs_dir, None).unwrap().jobs.is_empty());

        #[cfg(unix)]
        {
            // 2. Child exits immediately before handoff.
            assert!(start_with(
                &store,
                &spec,
                &[],
                "rev",
                false,
                Path::new("/usr/bin/false"),
                HANDOFF
            )
            .is_err());
            assert!(list(&jobs_dir, None).unwrap().jobs.is_empty());

            // 3. Child hangs past handoff timeout -> killed, reaped, and cleaned up.
            let err = start_with(
                &store,
                &spec,
                &[],
                "rev",
                false,
                Path::new("/bin/sleep"),
                Duration::from_millis(50),
            )
            .unwrap_err();
            assert!(
                err.to_string().contains("expired") || err.to_string().contains("handoff"),
                "{err}"
            );
            assert!(list(&jobs_dir, None).unwrap().jobs.is_empty());
        }
    }

    #[test]
    fn unknown_record_with_done_file_keeps_unknown_state_in_text_output() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("bad.json"), "{").unwrap();
        fs::write(dir.path().join("bad.done"), "0").unwrap();
        let job = read(dir.path(), "bad").unwrap();
        assert_eq!(job.state, "unknown");
        let rendered = crate::render::job(&job, false);
        let crate::render::Answer::Text(text) = rendered else {
            panic!("expected text answer");
        };
        assert!(
            text.contains("\tunknown\t"),
            "job_line must match job.state: {text}"
        );
        assert!(!text.contains("finished, exit 0"));
    }
}
