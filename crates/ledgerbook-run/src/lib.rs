//! The command adapter of ledgerbook (ADR 0005, ADR 0008). A measurement is a command that prints one
//! run as JSON on standard output. This crate starts the command, and the services a spec names,
//! through the [`Program`] port. It reads the run and adds the command line as the condition
//! `command`. It records nothing itself.
//!
//! Every program is started in its own process group (a job object on Windows), so everything it
//! starts ends with it, and an interruption or a time limit stops all of it.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ledgerbook::domain::{Conditions, RunData};
use ledgerbook_json::{run_data_from_json, JsonError};

/// What a started command produced. `code` is `None` when it was killed by a signal or stopped at
/// its time limit; both are failures like any other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    /// What the command wrote on standard output. Empty when it was stopped at its time limit.
    pub stdout: Vec<u8>,
    /// The exit code, or `None` when a signal or the time limit ended it.
    pub code: Option<i32>,
    /// The time from starting the command until it ended.
    pub elapsed: Duration,
    /// Whether the time limit was reached and the command was stopped.
    pub timed_out: bool,
    /// The largest resident memory the command used, in bytes.
    pub peak_memory: u64,
}

/// Whether a started service is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    /// The service is running.
    Running,
    /// It has ended, with this exit code (`None` when a signal ended it).
    Exited(Option<i32>),
}

/// What a stopped service used (ADR 0015, ADR 0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    /// The largest resident memory of the service's own process, from its start until it ended, in
    /// bytes. A process the service started is not counted.
    pub peak_memory: u64,
    /// On macOS, the kernel's lifetime peak of the physical footprint of the service's own process,
    /// in bytes (`ri_lifetime_max_phys_footprint`, as `/usr/bin/time -l` reports it). It counts the
    /// GPU memory the process held, which resident memory does not. Read after the process has
    /// ended and before it is reaped, so it covers its whole life. `None` on every other system.
    pub peak_footprint: Option<u64>,
}

/// A service started for a measurement. Dropping it stops the service and everything it started, so
/// no code path can forget to stop it.
pub trait Service {
    /// Whether the service is still running, and with what code it ended if it is not.
    fn state(&mut self) -> io::Result<ServiceState>;

    /// Stops the service and everything it started, waits until its process has ended, and returns
    /// what it used. A service that has already ended is not an error. An error means its memory
    /// could not be read; the service is stopped all the same.
    fn stop(&mut self) -> io::Result<Stopped>;
}

/// The port for starting programs. The system adapter is [`System`]; tests use a fake that can fail
/// on demand.
pub trait Program {
    /// Starts the program named by the first item, with the rest as its arguments, and waits for it
    /// for at most `limit` (no limit when `None`). An error means it could not be started, or, with
    /// the kind `Interrupted`, that the user interrupted the wait; the program is then stopped.
    fn execute(&self, argv: &[OsString], limit: Option<Duration>) -> io::Result<Execution>;

    /// Starts a program that keeps running, and returns without waiting for it.
    fn start_service(&self, argv: &[OsString]) -> io::Result<Box<dyn Service>>;
}

/// Whether the footprint of a service's process is read when it ends: a service's is, a command's
/// is not, because nothing records it.
const FOOTPRINT: bool = true;

/// How often a running program is checked against its time limit and for an interruption.
const POLL: Duration = Duration::from_millis(5);

/// How long a service gets to end after it is asked to, before what remains is killed.
const GRACE: Duration = Duration::from_secs(5);

/// Starts programs on this machine. The program is started directly, with no shell, its standard
/// input is empty, and its standard error goes to ours. A command's standard output is written to
/// a temporary file, so a process left holding it cannot hold the runner (ADR 0008).
#[derive(Default)]
pub struct System {
    /// Set when the user interrupts (Ctrl-C). Waits end promptly and stop what they wait for.
    interrupted: Arc<AtomicBool>,
}

impl System {
    /// A system that stops what it waits for when `interrupted` is set, as on Ctrl-C.
    pub fn new(interrupted: Arc<AtomicBool>) -> Self {
        System { interrupted }
    }
}

impl Program for System {
    fn execute(&self, argv: &[OsString], limit: Option<Duration>) -> io::Result<Execution> {
        let (program, args) = split(argv)?;
        let mut output = tempfile::tempfile()?;
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(output.try_clone()?))
            .stderr(Stdio::inherit());
        let start = Instant::now();
        let (mut child, group) = platform::spawn(&mut command)?;
        let waited = platform::wait(&mut child, &group, start, limit, &self.interrupted)?;
        // Whatever the command left running ends with it.
        group.kill();
        if waited.interrupted {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        let mut stdout = Vec::new();
        if !waited.timed_out {
            output.seek(SeekFrom::Start(0))?;
            output.read_to_end(&mut stdout)?;
        }
        Ok(Execution {
            stdout,
            code: if waited.timed_out {
                None
            } else {
                waited.status.code()
            },
            elapsed: start.elapsed(),
            timed_out: waited.timed_out,
            peak_memory: waited.peak_memory,
        })
    }

    fn start_service(&self, argv: &[OsString]) -> io::Result<Box<dyn Service>> {
        let (program, args) = split(argv)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        let (child, group) = platform::spawn(&mut command)?;
        Ok(Box::new(Running {
            child,
            group,
            ended: None,
            stopped: None,
        }))
    }
}

fn split(argv: &[OsString]) -> io::Result<(&OsString, &[OsString])> {
    argv.split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no command"))
}

/// A service started by [`System`]. Its first process is reaped by [`platform::try_reap`] and
/// [`platform::reap`], which read its peak memory and footprint as they do; never through `Child`.
struct Running {
    child: Child,
    group: platform::Group,
    /// How its first process ended, once it has been reaped.
    ended: Option<Ended>,
    /// Once it has been stopped: what it used, or `None` when that could not be read.
    stopped: Option<Option<Stopped>>,
}

/// How a process ended: its status, its peak memory in bytes, and, on macOS and when it was asked
/// for, its lifetime peak physical footprint in bytes.
struct Ended {
    status: ExitStatus,
    peak_memory: u64,
    peak_footprint: Option<u64>,
}

impl Service for Running {
    fn state(&mut self) -> io::Result<ServiceState> {
        if self.ended.is_none() {
            self.ended = platform::try_reap(&mut self.child, FOOTPRINT)?;
        }
        Ok(match &self.ended {
            Some(ended) => ServiceState::Exited(ended.status.code()),
            None => ServiceState::Running,
        })
    }

    /// Asks the group to end. When its first process has ended, or after [`GRACE`], whatever
    /// remains is killed, and the first process is reaped for its peak memory.
    fn stop(&mut self) -> io::Result<Stopped> {
        match self.stopped {
            Some(Some(stopped)) => Ok(stopped),
            Some(None) => Err(io::Error::other(
                "the memory of the service could not be read when it was stopped",
            )),
            None => {
                let result = self.end();
                // Whatever happened, the service is not stopped twice.
                self.stopped = Some(result.as_ref().ok().copied());
                result
            }
        }
    }
}

impl Running {
    fn end(&mut self) -> io::Result<Stopped> {
        if self.ended.is_none() {
            self.group.terminate();
            let deadline = Instant::now() + GRACE;
            while self.ended.is_none() && Instant::now() < deadline {
                match platform::try_reap(&mut self.child, FOOTPRINT) {
                    Ok(Some(ended)) => self.ended = Some(ended),
                    Ok(None) => thread::sleep(POLL),
                    Err(error) => {
                        self.group.kill();
                        return Err(error);
                    }
                }
            }
        }
        self.group.kill();
        let ended = match self.ended.take() {
            Some(ended) => ended,
            None => platform::reap(&mut self.child, FOOTPRINT)?,
        };
        Ok(Stopped {
            peak_memory: ended.peak_memory,
            peak_footprint: ended.peak_footprint,
        })
    }
}

impl Drop for Running {
    /// Stops the service, unless [`Service::stop`] already has.
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// How a child ended: its status, its peak memory in bytes, and why it was stopped, if it was.
struct Waited {
    status: ExitStatus,
    peak_memory: u64,
    timed_out: bool,
    interrupted: bool,
}

/// Process groups, waiting, and peak memory, for each system, for a command and a service alike.
/// Unix: a process group, and `wait4`, which returns the child's own resource use when it is reaped.
/// Windows: a job object that ends its processes when it closes, and the peak working set read from
/// the process handle after the process exits. Both memory figures are the largest resident memory
/// of the process. macOS also: a service's lifetime peak physical footprint, read with `waitid`
/// (`WNOWAIT`) and `proc_pid_rusage` after it has ended and before `wait4` reaps it.
#[cfg(unix)]
mod platform {
    use std::io;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command, ExitStatus};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Ended, Waited, POLL};

    /// Reaps the child if it has ended, with its own resource use, without waiting. With
    /// `footprint`, its peak footprint is read first, on macOS.
    pub fn try_reap(child: &mut Child, footprint: bool) -> io::Result<Option<Ended>> {
        wait4(child, libc::WNOHANG, footprint)
    }

    /// Waits until the child has ended, and reaps it with its own resource use. With `footprint`,
    /// its peak footprint is read first, on macOS.
    pub fn reap(child: &mut Child, footprint: bool) -> io::Result<Ended> {
        loop {
            match wait4(child, 0, footprint) {
                Ok(Some(ended)) => return Ok(ended),
                Ok(None) => continue,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn wait4(child: &Child, options: libc::c_int, footprint: bool) -> io::Result<Option<Ended>> {
        let pid = libc::pid_t::try_from(child.id())
            .map_err(|_| io::Error::other("a process id out of range"))?;
        #[cfg(target_os = "macos")]
        let peak_footprint = if footprint {
            match footprint_at_end(pid, options)? {
                Some(bytes) => Some(bytes),
                // It has not ended.
                None => return Ok(None),
            }
        } else {
            None
        };
        // Other Unix systems keep no lifetime peak footprint.
        #[cfg(not(target_os = "macos"))]
        let peak_footprint = {
            let _ = footprint;
            None
        };
        let mut status: libc::c_int = 0;
        // SAFETY: `pid` is our own child, reaped only here; `status` and `usage` are valid for
        // writes for the duration of the call.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let reaped = unsafe { libc::wait4(pid, &mut status, options, &mut usage) };
        if reaped == pid {
            Ok(Some(Ended {
                status: ExitStatus::from_raw(status),
                peak_memory: peak_bytes(&usage),
                peak_footprint,
            }))
        } else if reaped == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(None)
        }
    }

    /// Waits until the child `pid` has ended (or, with `WNOHANG` in `options`, sees whether it has),
    /// without reaping it, and reads the lifetime peak of its physical footprint, which the kernel
    /// keeps on macOS only, while it is a zombie. `None` when it has not ended. The caller reaps it.
    #[cfg(target_os = "macos")]
    fn footprint_at_end(pid: libc::pid_t, options: libc::c_int) -> io::Result<Option<u64>> {
        let id =
            libc::id_t::try_from(pid).map_err(|_| io::Error::other("a process id out of range"))?;
        // SAFETY: `info` is valid for writes for the call. WNOWAIT leaves the child to be reaped by
        // `wait4`, so its process id stays ours while it is read below.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOWAIT | (options & libc::WNOHANG);
        if unsafe { libc::waitid(libc::P_PID, id, &mut info, flags) } == -1 {
            return Err(io::Error::last_os_error());
        }
        if info.si_pid != pid {
            return Ok(None);
        }
        // SAFETY: `usage` is a `rusage_info_v4`, the struct the flavor RUSAGE_INFO_V4 writes, valid
        // for writes for the call; `pid` is our child, ended and not yet reaped.
        let mut usage: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let read = unsafe {
            libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V4,
                (&mut usage as *mut libc::rusage_info_v4).cast::<libc::rusage_info_t>(),
            )
        };
        if read != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(usage.ri_lifetime_max_phys_footprint))
    }

    /// The process group of a started program. Its id is the id of its first process.
    pub struct Group(libc::pid_t);

    pub fn spawn(command: &mut Command) -> io::Result<(Child, Group)> {
        command.process_group(0);
        let child = command.spawn()?;
        let pid = libc::pid_t::try_from(child.id())
            .map_err(|_| io::Error::other("a process id out of range"))?;
        Ok((child, Group(pid)))
    }

    impl Group {
        /// Asks every process of the group to end.
        pub fn terminate(&self) {
            self.signal(libc::SIGTERM);
        }

        /// Ends every process of the group at once. A group with no process left is not an error.
        pub fn kill(&self) {
            self.signal(libc::SIGKILL);
        }

        fn signal(&self, signal: libc::c_int) {
            // SAFETY: kill(2) with a negative id signals the process group of that id, which this
            // program created in `spawn`. An ended group returns ESRCH, which is ignored. The id
            // could only be reused by a new group after every process of ours has ended and the
            // first one was reaped, a window of microseconds in which a stray signal needs a new
            // group with exactly this id.
            unsafe {
                libc::kill(-self.0, signal);
            }
        }
    }

    pub fn wait(
        child: &mut Child,
        group: &Group,
        start: Instant,
        limit: Option<Duration>,
        interrupted: &AtomicBool,
    ) -> io::Result<Waited> {
        let (mut timed_out, mut was_interrupted) = (false, false);
        loop {
            if let Some(ended) = try_reap(child, false)? {
                return Ok(Waited {
                    status: ended.status,
                    peak_memory: ended.peak_memory,
                    timed_out,
                    interrupted: was_interrupted,
                });
            }
            if !timed_out && !was_interrupted {
                if interrupted.load(Ordering::SeqCst) {
                    group.kill();
                    was_interrupted = true;
                } else if limit.is_some_and(|limit| start.elapsed() >= limit) {
                    group.kill();
                    timed_out = true;
                }
            }
            thread::sleep(POLL);
        }
    }

    /// `ru_maxrss` is in bytes on macOS and in kibibytes elsewhere.
    fn peak_bytes(usage: &libc::rusage) -> u64 {
        let maxrss = u64::try_from(usage.ru_maxrss).unwrap_or(0);
        if cfg!(target_os = "macos") {
            maxrss
        } else {
            maxrss * 1024
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };

    use super::{Ended, Waited, POLL};

    /// Reaps the child if it has ended, with its peak working set, without waiting. Windows keeps
    /// no lifetime peak footprint, so none is read.
    pub fn try_reap(child: &mut Child, _footprint: bool) -> io::Result<Option<Ended>> {
        match child.try_wait()? {
            Some(status) => Ok(Some(Ended {
                status,
                peak_memory: peak_working_set(child)?,
                peak_footprint: None,
            })),
            None => Ok(None),
        }
    }

    /// Waits until the child has ended, with its peak working set.
    pub fn reap(child: &mut Child, _footprint: bool) -> io::Result<Ended> {
        let status = child.wait()?;
        Ok(Ended {
            status,
            peak_memory: peak_working_set(child)?,
            peak_footprint: None,
        })
    }

    /// A job object that holds a started program and everything it starts. Closing it ends them.
    pub struct Group(HANDLE);

    pub fn spawn(command: &mut Command) -> io::Result<(Child, Group)> {
        let group = Group::new()?;
        let mut child = command.spawn()?;
        // SAFETY: both handles are open and ours; the child's stays open while `child` lives.
        let assigned = unsafe { AssignProcessToJobObject(group.0, child.as_raw_handle()) };
        if assigned == 0 {
            let error = io::Error::last_os_error();
            let _ = child.kill();
            return Err(error);
        }
        Ok((child, group))
    }

    impl Group {
        fn new() -> io::Result<Group> {
            // SAFETY: no attributes and no name; the returned handle is checked before use.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let group = Group(job);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .unwrap_or(0);
            // SAFETY: `info` is a valid struct of the class and size given, for the call.
            let set = unsafe {
                SetInformationJobObject(
                    group.0,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                    size,
                )
            };
            if set == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(group)
        }

        /// Windows has no gentle request for a process to end; the job is ended at once.
        pub fn terminate(&self) {
            self.kill();
        }

        pub fn kill(&self) {
            // SAFETY: the job handle is open. Ending a job with no process left is harmless.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: the handle is open and closed once; the job kills what remains on close.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub fn wait(
        child: &mut Child,
        group: &Group,
        start: Instant,
        limit: Option<Duration>,
        interrupted: &AtomicBool,
    ) -> io::Result<Waited> {
        let (mut timed_out, mut was_interrupted) = (false, false);
        loop {
            if let Some(ended) = try_reap(child, false)? {
                return Ok(Waited {
                    status: ended.status,
                    peak_memory: ended.peak_memory,
                    timed_out,
                    interrupted: was_interrupted,
                });
            }
            if !timed_out && !was_interrupted {
                if interrupted.load(Ordering::SeqCst) {
                    group.kill();
                    was_interrupted = true;
                } else if limit.is_some_and(|limit| start.elapsed() >= limit) {
                    group.kill();
                    timed_out = true;
                }
            }
            thread::sleep(POLL);
        }
    }

    /// The peak working set of the process, which stays readable after it exits while its handle is
    /// open.
    fn peak_working_set(child: &Child) -> io::Result<u64> {
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).unwrap_or(0);
        counters.cb = size;
        // SAFETY: the handle belongs to our child and stays open while `child` lives; the counters
        // struct is written by the call, and its size is passed.
        let ok = unsafe { GetProcessMemoryInfo(child.as_raw_handle(), &mut counters, size) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(counters.PeakWorkingSetSize as u64)
    }
}

/// The conditions of the machine, which every run has whoever records it: the operating system, the
/// architecture, and the version of ledgerbook.
pub fn machine_conditions() -> Conditions {
    [
        ("os", std::env::consts::OS),
        ("arch", std::env::consts::ARCH),
        ("ledgerbook_version", env!("CARGO_PKG_VERSION")),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect()
}

/// Reads a run from a command's standard output. The output must be UTF-8 text in the JSON form.
pub fn read_run(stdout: &[u8], recorded_at_ms: i64) -> Result<RunData, JsonError> {
    let text = std::str::from_utf8(stdout)
        .map_err(|error| JsonError::Malformed(format!("the output is not UTF-8 text ({error})")))?;
    run_data_from_json(text, recorded_at_ms)
}

#[derive(Debug)]
/// Why a measurement command did not give a run.
pub enum MeasureError {
    /// No command was given.
    NoCommand,
    /// The program could not be started, for example because it is not installed.
    NotStarted(io::Error),
    /// The command ran and did not succeed. Nothing is read from its output.
    Failed {
        /// The exit code, or `None` when a signal ended the command.
        code: Option<i32>,
    },
    /// The command's standard output is not a valid run.
    Output(JsonError),
    /// The user interrupted the wait (Ctrl-C). The command was stopped.
    Interrupted,
}

impl fmt::Display for MeasureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => write!(f, "no command given; write it after --"),
            Self::NotStarted(error) => write!(f, "the command could not be started: {error}"),
            Self::Interrupted => write!(
                f,
                "interrupted; the command was stopped and nothing was recorded"
            ),
            Self::Failed { code: Some(code) } => {
                write!(
                    f,
                    "the command failed with exit code {code}; nothing was recorded"
                )
            }
            Self::Failed { code: None } => {
                write!(
                    f,
                    "the command was killed by a signal; nothing was recorded"
                )
            }
            Self::Output(error) => {
                write!(
                    f,
                    "the command's output is not a run: {error}; nothing was recorded"
                )
            }
        }
    }
}

impl std::error::Error for MeasureError {}

/// Runs the command and reads the run it prints. `recorded_at_ms` is the time the run is stamped
/// with. The command line is the condition `command`, unless the output sets that condition itself.
pub fn measure(
    program: &dyn Program,
    argv: &[OsString],
    recorded_at_ms: i64,
) -> Result<RunData, MeasureError> {
    if argv.is_empty() {
        return Err(MeasureError::NoCommand);
    }
    let execution = program
        .execute(argv, None)
        .map_err(|error| match error.kind() {
            io::ErrorKind::Interrupted => MeasureError::Interrupted,
            _ => MeasureError::NotStarted(error),
        })?;
    if execution.code != Some(0) {
        return Err(MeasureError::Failed {
            code: execution.code,
        });
    }
    let mut data = read_run(&execution.stdout, recorded_at_ms).map_err(MeasureError::Output)?;
    // Only the program is recorded: its arguments may hold a secret, and what is recorded is stored
    // and shown (ADR 0009). A spec's command is recorded in full, by the runner.
    data.conditions
        .entry("command".to_string())
        .or_insert_with(|| argv[0].to_string_lossy().into_owned());
    Ok(data)
}

/// The command as it would be typed: arguments with spaces or quotes are quoted.
pub fn command_line(argv: &[OsString]) -> String {
    argv.iter()
        .map(|arg| {
            let text = arg.to_string_lossy();
            if text.is_empty() || text.contains([' ', '\t', '"']) {
                format!("\"{}\"", text.replace('"', "\\\""))
            } else {
                text.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that prints what it is told and exits as it is told, or fails to start.
    struct Fake {
        stdout: Vec<u8>,
        code: Option<i32>,
        start_error: Option<io::ErrorKind>,
    }

    impl Fake {
        fn prints(text: &str) -> Self {
            Fake {
                stdout: text.as_bytes().to_vec(),
                code: Some(0),
                start_error: None,
            }
        }
    }

    impl Program for Fake {
        fn start_service(&self, _: &[OsString]) -> io::Result<Box<dyn Service>> {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }

        fn execute(&self, _: &[OsString], _: Option<Duration>) -> io::Result<Execution> {
            match self.start_error {
                Some(kind) => Err(io::Error::from(kind)),
                None => Ok(Execution {
                    stdout: self.stdout.clone(),
                    code: self.code,
                    elapsed: Duration::ZERO,
                    timed_out: false,
                    peak_memory: 0,
                }),
            }
        }
    }

    const RUN: &str = r#"{"measurement":"cold-load","group":"g1","observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_output_is_read_as_a_run_stamped_with_the_given_time() {
        let data = measure(&Fake::prints(RUN), &argv(&["bench"]), 42).expect("a run");
        assert_eq!(data.measurement, "cold-load");
        assert_eq!(data.group.as_deref(), Some("g1"));
        assert_eq!(data.recorded_at_ms, 42);
        assert_eq!(data.observations.len(), 1);
        assert_eq!(data.raw.as_deref(), Some(RUN));
    }

    #[test]
    fn the_machine_conditions_name_the_system_the_architecture_and_the_version() {
        let conditions = machine_conditions();
        assert_eq!(
            conditions.get("os").map(String::as_str),
            Some(std::env::consts::OS)
        );
        assert_eq!(
            conditions.get("arch").map(String::as_str),
            Some(std::env::consts::ARCH)
        );
        assert_eq!(
            conditions.get("ledgerbook_version").map(String::as_str),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(conditions.len(), 3);
    }

    #[test]
    fn only_the_program_is_recorded_as_the_command_condition_never_its_arguments() {
        let data = measure(
            &Fake::prints(RUN),
            &argv(&["./bench", "--token", "s3cret-value", "a b", ""]),
            0,
        )
        .expect("a run");
        assert_eq!(
            data.conditions.get("command").map(String::as_str),
            Some("./bench")
        );
        let everything = format!("{data:?}");
        assert!(!everything.contains("s3cret-value"), "{everything}");
    }

    #[test]
    fn a_command_condition_in_the_output_is_kept() {
        let text = r#"{"measurement":"m","conditions":{"command":"mine"},"observations":[{"name":"x","kind":"number","value":1,"unit":"s","better":"lower"}]}"#;
        let data = measure(&Fake::prints(text), &argv(&["bench"]), 0).expect("a run");
        assert_eq!(
            data.conditions.get("command").map(String::as_str),
            Some("mine")
        );
    }

    #[test]
    fn no_command_is_refused() {
        let error = measure(&Fake::prints(RUN), &[], 0).unwrap_err();
        assert!(matches!(error, MeasureError::NoCommand), "{error:?}");
    }

    #[test]
    fn a_program_that_cannot_start_is_reported() {
        let fake = Fake {
            stdout: Vec::new(),
            code: None,
            start_error: Some(io::ErrorKind::NotFound),
        };
        let error = measure(&fake, &argv(&["missing"]), 0).unwrap_err();
        assert!(
            matches!(&error, MeasureError::NotStarted(e) if e.kind() == io::ErrorKind::NotFound),
            "{error:?}"
        );
    }

    #[test]
    fn a_failing_command_is_reported_and_its_output_is_not_read() {
        let fake = Fake {
            stdout: b"not json".to_vec(),
            code: Some(3),
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(
            matches!(error, MeasureError::Failed { code: Some(3) }),
            "{error:?}"
        );
    }

    #[test]
    fn a_command_killed_by_a_signal_is_a_failure() {
        let fake = Fake {
            stdout: RUN.as_bytes().to_vec(),
            code: None,
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(
            matches!(error, MeasureError::Failed { code: None }),
            "{error:?}"
        );
    }

    #[test]
    fn output_that_is_not_a_run_is_reported() {
        let error = measure(&Fake::prints("took 8944 ms"), &argv(&["bench"]), 0).unwrap_err();
        assert!(matches!(error, MeasureError::Output(_)), "{error:?}");
    }

    #[test]
    fn output_that_is_not_text_is_reported() {
        let fake = Fake {
            stdout: vec![0xff, 0xfe],
            code: Some(0),
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(matches!(error, MeasureError::Output(_)), "{error:?}");
    }

    #[cfg(unix)]
    fn shell(script: &str) -> Vec<OsString> {
        argv(&["sh", "-c", script])
    }

    #[cfg(windows)]
    fn shell(script: &str) -> Vec<OsString> {
        argv(&["cmd", "/C", script])
    }

    #[cfg(unix)]
    fn print(text: &str) -> String {
        format!("printf '%s' '{text}'")
    }

    #[cfg(windows)]
    fn print(text: &str) -> String {
        format!("echo {text}")
    }

    #[test]
    fn the_system_program_runs_a_command_and_reads_its_run() {
        let data = measure(&System::default(), &shell(&print(RUN)), 7).expect("a run");
        assert_eq!(data.measurement, "cold-load");
        assert_eq!(data.recorded_at_ms, 7);
    }

    #[test]
    fn the_system_program_reports_a_failing_command() {
        let error = measure(&System::default(), &shell("exit 3"), 0).unwrap_err();
        assert!(
            matches!(error, MeasureError::Failed { code: Some(3) }),
            "{error:?}"
        );
    }

    #[test]
    fn the_system_program_reports_a_missing_program() {
        let error = measure(
            &System::default(),
            &argv(&["ledgerbook-no-such-program-here"]),
            0,
        )
        .unwrap_err();
        assert!(matches!(error, MeasureError::NotStarted(_)), "{error:?}");
    }

    #[cfg(unix)]
    fn sleeping(seconds: u32) -> Vec<OsString> {
        argv(&["sh", "-c", &format!("sleep {seconds}")])
    }

    #[cfg(windows)]
    fn sleeping(seconds: u32) -> Vec<OsString> {
        argv(&[
            "cmd",
            "/C",
            &format!("ping -n {} 127.0.0.1 > nul", seconds + 1),
        ])
    }

    #[test]
    fn the_system_program_stops_a_command_at_its_time_limit() {
        let started = Instant::now();
        let execution = System::default()
            .execute(&sleeping(30), Some(Duration::from_millis(200)))
            .expect("the program starts");
        assert!(execution.timed_out);
        assert_eq!(execution.code, None);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the limit did not hold"
        );
    }

    #[test]
    fn the_system_program_reports_the_time_a_command_took() {
        let execution = System::default()
            .execute(&argv(&["sh", "-c", "exit 0"]), None)
            .expect("the program starts");
        assert!(!execution.timed_out);
        assert!(execution.elapsed < Duration::from_secs(20));
    }

    #[cfg(unix)]
    fn allocating(megabytes: u32) -> Vec<OsString> {
        // The shell keeps the output in memory, so its resident size grows with it.
        argv(&[
            "sh",
            "-c",
            &format!(
                "x=$(head -c {} /dev/zero | tr '\\0' a); test -n \"$x\"",
                megabytes * 1_048_576
            ),
        ])
    }

    #[cfg(windows)]
    fn allocating(_megabytes: u32) -> Vec<OsString> {
        argv(&["cmd", "/C", "exit 0"])
    }

    #[test]
    fn the_peak_memory_of_a_command_is_reported_in_bytes() {
        let small = System::default()
            .execute(&argv(&["sh", "-c", "exit 0"]), None)
            .unwrap();
        assert!(small.peak_memory > 0, "a process always uses some memory");
        assert!(
            small.peak_memory < 1 << 34,
            "{} is not a byte count",
            small.peak_memory
        );
        let big = System::default().execute(&allocating(40), None).unwrap();
        #[cfg(unix)]
        assert!(
            big.peak_memory >= 20 << 20,
            "{} bytes for a 40 MiB output",
            big.peak_memory
        );
        #[cfg(windows)]
        assert!(big.peak_memory > 0);
    }

    /// A command that leaves a child holding its standard output must not hold the runner: the
    /// output is what the command wrote before it exited, and the child does not matter.
    #[cfg(unix)]
    #[test]
    fn a_child_left_holding_the_output_does_not_hold_the_runner() {
        let started = Instant::now();
        let execution = System::default()
            .execute(&argv(&["sh", "-c", "sleep 6 & exit 0"]), None)
            .expect("the program starts");
        assert_eq!(execution.code, Some(0));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "waited {:?} for a leftover child",
            started.elapsed()
        );
    }

    #[cfg(unix)]
    mod processes {
        use std::path::PathBuf;
        use std::sync::atomic::Ordering;

        use super::*;

        fn scratch(name: &str) -> PathBuf {
            let dir =
                std::env::temp_dir().join(format!("ledgerbook-run-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        /// The process id a script wrote to a file, once it has.
        fn written_pid(file: &std::path::Path) -> libc::pid_t {
            for _ in 0..400 {
                if let Ok(text) = std::fs::read_to_string(file) {
                    if let Ok(pid) = text.trim().parse() {
                        return pid;
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("no process id was written to {}", file.display());
        }

        fn alive(pid: libc::pid_t) -> bool {
            // SAFETY: signal 0 only checks that the process exists.
            unsafe { libc::kill(pid, 0) == 0 }
        }

        /// Waits for a process to be gone: it may need a moment after it is killed.
        fn gone(pid: libc::pid_t) -> bool {
            for _ in 0..400 {
                if !alive(pid) {
                    return true;
                }
                thread::sleep(Duration::from_millis(10));
            }
            false
        }

        fn sh(script: &str) -> Vec<OsString> {
            argv(&["sh", "-c", script])
        }

        #[test]
        fn a_command_stopped_at_its_limit_takes_its_children_with_it() {
            let dir = scratch("limit");
            let file = dir.join("pid");
            let script = format!("sleep 30 & echo $! > {}; wait", file.display());
            let execution = System::default()
                .execute(&sh(&script), Some(Duration::from_millis(300)))
                .unwrap();
            assert!(execution.timed_out);
            assert!(gone(written_pid(&file)), "the child outlived its command");
        }

        #[test]
        fn what_a_command_leaves_running_ends_with_it() {
            let dir = scratch("leftover");
            let file = dir.join("pid");
            let script = format!("sleep 30 & echo $! > {}; exit 0", file.display());
            let execution = System::default().execute(&sh(&script), None).unwrap();
            assert_eq!(execution.code, Some(0));
            assert!(
                gone(written_pid(&file)),
                "a leftover process was not stopped"
            );
        }

        #[test]
        fn a_service_is_running_until_it_is_dropped_and_then_it_and_its_children_are_gone() {
            let dir = scratch("service");
            let (own, child) = (dir.join("own"), dir.join("child"));
            let script = format!(
                "sleep 30 & echo $! > {}; echo $$ > {}; wait",
                child.display(),
                own.display()
            );
            let mut service = System::default().start_service(&sh(&script)).unwrap();
            let (own, child) = (written_pid(&own), written_pid(&child));
            assert_eq!(service.state().unwrap(), ServiceState::Running);
            assert!(alive(own) && alive(child));
            drop(service);
            assert!(gone(own), "the service outlived its handle");
            assert!(gone(child), "the service's child outlived its handle");
        }

        #[test]
        fn a_stopped_service_reports_at_least_the_memory_it_allocated() {
            // The shell keeps the text in memory, says so, and waits to be stopped.
            let mut service = holding("service-memory", 40);
            let stopped = service.stop().expect("the service stops");
            assert!(
                stopped.peak_memory >= 40 << 20,
                "{} bytes for a 40 MiB string",
                stopped.peak_memory
            );
            assert_eq!(
                service.stop().unwrap(),
                stopped,
                "a second stop gives the same answer"
            );
        }

        /// Starts a service that keeps `megabytes` MiB of text in memory, and waits until it has.
        fn holding(name: &str, megabytes: u64) -> Box<dyn Service> {
            let dir = scratch(name);
            let file = dir.join("allocated");
            let script = format!(
                "x=$(head -c {} /dev/zero | tr '\\0' a); test -n \"$x\"; touch {}; while :; do sleep 1; done",
                megabytes * 1_048_576,
                file.display()
            );
            let service = System::default().start_service(&sh(&script)).unwrap();
            for _ in 0..1000 {
                if file.exists() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(file.exists(), "the service did not allocate in time");
            service
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_stopped_service_reports_at_least_the_footprint_it_allocated() {
            let mut service = holding("service-footprint", 100);
            let stopped = service.stop().expect("the service stops");
            let footprint = stopped.peak_footprint.expect("macOS reads a footprint");
            assert!(
                footprint >= 100 << 20,
                "{footprint} bytes for a 100 MiB string"
            );
            assert!(footprint < 1 << 34, "{footprint} is not a byte count");
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_service_that_ended_before_it_was_stopped_still_reports_its_footprint() {
            let mut service = System::default().start_service(&sh("exit 0")).unwrap();
            for _ in 0..400 {
                if service.state().unwrap() != ServiceState::Running {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let stopped = service.stop().expect("an ended service stops");
            assert!(stopped.peak_footprint.is_some_and(|bytes| bytes > 0));
        }

        #[cfg(not(target_os = "macos"))]
        #[test]
        fn a_service_has_no_footprint_off_macos() {
            let mut service = holding("service-no-footprint", 1);
            assert_eq!(service.stop().unwrap().peak_footprint, None);
        }

        #[test]
        fn a_service_that_ended_before_it_was_stopped_still_reports_its_memory() {
            let mut service = System::default().start_service(&sh("exit 3")).unwrap();
            for _ in 0..400 {
                if service.state().unwrap() != ServiceState::Running {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(service.state().unwrap(), ServiceState::Exited(Some(3)));
            let stopped = service.stop().expect("an ended service stops");
            assert!(stopped.peak_memory > 0, "a process always uses some memory");
        }

        #[test]
        fn a_service_that_exits_reports_its_code() {
            let mut service = System::default().start_service(&sh("exit 3")).unwrap();
            for _ in 0..400 {
                if let ServiceState::Exited(code) = service.state().unwrap() {
                    assert_eq!(code, Some(3));
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the service did not end");
        }

        #[test]
        fn a_service_that_ignores_the_request_to_end_is_killed_after_the_grace_period() {
            let dir = scratch("stubborn");
            let file = dir.join("pid");
            let script = format!(
                "trap '' TERM; echo $$ > {}; while :; do sleep 1; done",
                file.display()
            );
            let service = System::default().start_service(&sh(&script)).unwrap();
            let pid = written_pid(&file);
            let started = Instant::now();
            drop(service);
            assert!(
                started.elapsed() >= Duration::from_secs(4),
                "killed before the grace period"
            );
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "the kill did not hold"
            );
            assert!(gone(pid));
        }

        #[test]
        fn a_program_that_cannot_start_as_a_service_is_an_error() {
            let error = System::default()
                .start_service(&argv(&["ledgerbook-no-such-program-here"]))
                .map(|_| ())
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        fn an_interruption_stops_the_wait_and_what_it_waits_for() {
            let dir = scratch("interrupt");
            let file = dir.join("pid");
            let script = format!("echo $$ > {}; sleep 30", file.display());
            let flag = Arc::new(AtomicBool::new(false));
            let setter = flag.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                setter.store(true, Ordering::SeqCst);
            });
            let started = Instant::now();
            let error = System::new(flag).execute(&sh(&script), None).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            assert!(started.elapsed() < Duration::from_secs(10));
            assert!(
                gone(written_pid(&file)),
                "the command outlived the interruption"
            );
        }

        #[test]
        fn measure_reports_an_interruption_as_its_own_error() {
            let flag = Arc::new(AtomicBool::new(true));
            let error = measure(&System::new(flag), &sh("sleep 30"), 0).unwrap_err();
            assert!(matches!(error, MeasureError::Interrupted), "{error:?}");
        }
    }
}
