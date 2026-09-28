//! Each invocation lives in a transient user service. The service's main helper exits
//! on owner EOF, so systemd also cleans descendants after Porter is killed.
use crate::process::ManagedProcess;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{Fd, OwnedObjectPath, Value},
};

const START_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LAUNCH: usize = 4 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
struct Launch {
    program: Vec<u8>,
    args: Vec<Vec<u8>>,
    env: Vec<(Vec<u8>, Vec<u8>)>,
    cwd: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Started(u32),
    Exited(i32),
    Error(String),
}

fn write_frame<T: Serialize>(stream: &mut UnixStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_LAUNCH {
        return Err(io::Error::other("Process launch frame is too large"));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}
fn read_frame<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut len = [0; 4];
    stream.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_LAUNCH {
        return Err(io::Error::other("Process launch frame is too large"));
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
fn pipe() -> io::Result<(File, File)> {
    let mut fds = [-1; 2];
    // SAFETY: pipe2 writes exactly two descriptors to this array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) })
}
fn connection() -> io::Result<Connection> {
    // Address the account's user manager independently of the desktop Secret Service bus.
    let address = format!("unix:path=/run/user/{}/bus", unsafe { libc::geteuid() });
    zbus::blocking::connection::Builder::address(address.as_str())
        .map_err(io::Error::other)?
        .method_timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| {
            io::Error::other(format!(
                "Cannot contact systemd user manager. Run Porter in an Ubuntu desktop session: {e}"
            ))
        })
}
fn manager(connection: &Connection) -> io::Result<Proxy<'_>> {
    Proxy::new(
        connection,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .map_err(io::Error::other)
}
fn stop(connection: &Connection, unit: &str) -> io::Result<()> {
    match manager(connection)?.call::<_, _, OwnedObjectPath>("StopUnit", &(unit, "replace")) {
        Ok(_) => Ok(()),
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.systemd1.NoSuchUnit" =>
        {
            Ok(())
        }
        Err(e) => Err(io::Error::other(e)),
    }
}
fn inactive(connection: &Connection, unit: &str) -> io::Result<bool> {
    let path: OwnedObjectPath = match manager(connection)?.call("GetUnit", &(unit,)) {
        Ok(path) => path,
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.systemd1.NoSuchUnit" =>
        {
            return Ok(true);
        }
        Err(e) => return Err(io::Error::other(e)),
    };
    let proxy = Proxy::new(
        connection,
        "org.freedesktop.systemd1",
        path,
        "org.freedesktop.systemd1.Unit",
    )
    .map_err(io::Error::other)?;
    let state: String = proxy
        .get_property("ActiveState")
        .map_err(io::Error::other)?;
    if !matches!(state.as_str(), "inactive" | "failed") {
        return Ok(false);
    }
    let service = Proxy::new(
        connection,
        "org.freedesktop.systemd1",
        proxy.path().to_owned(),
        "org.freedesktop.systemd1.Service",
    )
    .map_err(io::Error::other)?;
    let cgroup: String = service
        .get_property("ControlGroup")
        .map_err(io::Error::other)?;
    if cgroup.is_empty() {
        return Ok(true);
    }
    match fs::read_to_string(format!("/sys/fs/cgroup{cgroup}/cgroup.events")) {
        Ok(events) => Ok(events.lines().any(|line| line == "populated 0")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

#[derive(Default)]
struct Status {
    exit: Option<i32>,
    error: Option<String>,
}
pub struct LinuxProcess {
    pid: u32,
    pidfd: Option<File>,
    commands: mpsc::Sender<()>,
    status: Arc<Mutex<Status>>,
    stdout: Option<File>,
    stderr: Option<File>,
}
pub fn spawn(command: &mut Command) -> io::Result<LinuxProcess> {
    let mut env: HashMap<OsString, OsString> = std::env::vars_os().collect();
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            env.insert(name.to_owned(), value.to_owned());
        } else {
            env.remove(name);
        }
    }
    let launch = Launch {
        program: command.get_program().as_bytes().to_vec(),
        args: command.get_args().map(|a| a.as_bytes().to_vec()).collect(),
        env: env
            .into_iter()
            .map(|(k, v)| (k.into_vec(), v.into_vec()))
            .collect(),
        cwd: command
            .get_current_dir()
            .map(|p| Ok(p.to_owned()))
            .unwrap_or_else(std::env::current_dir)?
            .as_os_str()
            .as_bytes()
            .to_vec(),
    };
    let (mut control, service_control) = UnixStream::pair()?;
    control.set_read_timeout(Some(START_TIMEOUT))?;
    control.set_write_timeout(Some(START_TIMEOUT))?;
    let (stdout, stdout_writer) = pipe()?;
    let (stderr, stderr_writer) = pipe()?;
    let (commands, requests) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let status = Arc::new(Mutex::new(Status::default()));
    let worker_status = status.clone();
    thread::spawn(move || {
        let mut service = None;
        let result = (|| -> io::Result<()> {
            let connection = connection()?;
            let unit = format!("porter-{}.service", super::random_token()?);
            // /proc pins the running binary across an atomic deploy of a new executable.
            let executable = format!("/proc/{}/exe", std::process::id());
            let exec = vec![(
                executable.clone(),
                vec![executable, "--porter-supervise".into()],
                false,
            )];
            let properties = vec![
                ("Description", Value::from("Porter managed SSH invocation")),
                ("Type", Value::from("exec")),
                ("Restart", Value::from("no")),
                ("KillMode", Value::from("control-group")),
                ("SendSIGKILL", Value::from(true)),
                ("TimeoutStopUSec", Value::from(1_000_000u64)),
                ("CollectMode", Value::from("inactive-or-failed")),
                ("ExecStart", Value::from(exec)),
                (
                    "StandardInputFileDescriptor",
                    Value::from(Fd::from(service_control.as_fd())),
                ),
                (
                    "StandardOutputFileDescriptor",
                    Value::from(Fd::from(stdout_writer.as_fd())),
                ),
                (
                    "StandardErrorFileDescriptor",
                    Value::from(Fd::from(stderr_writer.as_fd())),
                ),
            ];
            // Remember the unit before dispatch: even an uncertain D-Bus reply must clean up.
            service = Some((connection, unit));
            let (connection, unit) = service.as_ref().unwrap();
            let _: OwnedObjectPath = manager(connection)?
                .call(
                    "StartTransientUnit",
                    &(
                        unit.as_str(),
                        "fail",
                        properties,
                        Vec::<(String, Vec<(String, Value<'_>)>)>::new(),
                    ),
                )
                .map_err(io::Error::other)?;
            drop(service_control);
            drop(stdout_writer);
            drop(stderr_writer);
            write_frame(&mut control, &launch)?;
            let pid = match read_frame::<Reply>(&mut control)? {
                Reply::Started(pid) if pid != 0 => pid,
                Reply::Error(error) => return Err(io::Error::other(error)),
                _ => return Err(io::Error::other("Invalid process startup reply")),
            };
            ready_tx
                .send(Ok(pid))
                .map_err(|_| io::Error::other("Process startup canceled"))?;
            // The read worker owns the lifetime connection. A channel disconnect only happens
            // after the service closes its copy; service state is independently verified below.
            let (exit_tx, exit_rx) = mpsc::sync_channel(1);
            let mut reader = control.try_clone()?;
            reader.set_read_timeout(None)?;
            thread::spawn(move || {
                let _ = exit_tx.send(read_frame::<Reply>(&mut reader));
            });
            let mut exit_code = None;
            let mut stopping = false;
            loop {
                match requests.recv_timeout(Duration::from_millis(50)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => stopping = true,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if let Ok(reply) = exit_rx.try_recv() {
                    exit_code = Some(match reply {
                        Ok(Reply::Exited(code)) => code,
                        Ok(Reply::Error(e)) => {
                            worker_status.lock().unwrap().error = Some(e);
                            -1
                        }
                        _ => -1,
                    });
                    stopping = true;
                }
                if stopping {
                    let _ = control.shutdown(std::net::Shutdown::Both);
                    if let Err(e) = stop(connection, unit) {
                        worker_status.lock().unwrap().error = Some(e.to_string());
                    }
                }
                match inactive(connection, unit) {
                    Ok(true) => {
                        if exit_code.is_none()
                            && let Ok(Ok(Reply::Exited(code))) =
                                exit_rx.recv_timeout(Duration::from_millis(100))
                        {
                            exit_code = Some(code);
                        }
                        let _ = control.shutdown(std::net::Shutdown::Both);
                        let mut state = worker_status.lock().unwrap();
                        state.exit = Some(exit_code.unwrap_or(-1));
                        state.error = None;
                        return Ok(());
                    }
                    Ok(false) => {}
                    Err(e) => {
                        worker_status.lock().unwrap().error = Some(e.to_string());
                        stopping = true;
                    }
                }
            }
        })();
        if let Err(error) = result {
            let _ = control.shutdown(std::net::Shutdown::Both);
            if let Some((connection, unit)) = service {
                // Keep cleanup ownership on uncertain startup failures too.
                while !inactive(&connection, &unit).unwrap_or(false) {
                    let _ = stop(&connection, &unit);
                    thread::sleep(Duration::from_millis(100));
                }
            }
            let error = error.to_string();
            let _ = ready_tx.send(Err(error.clone()));
            worker_status.lock().unwrap().error = Some(error);
        }
    });
    let pid = ready_rx
        .recv_timeout(START_TIMEOUT + Duration::from_secs(3))
        .map_err(|_| io::Error::other("Managed process startup timed out"))?
        .map_err(io::Error::other)?;
    // A pidfd distinguishes process exit from temporary /proc permissions during
    // exit, without confusing SSH's exit with an unrelated listener failure.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    let pidfd = if fd >= 0 {
        Some(unsafe { File::from_raw_fd(fd as i32) })
    } else if io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        None
    } else {
        return Err(io::Error::last_os_error());
    };
    Ok(LinuxProcess {
        pid,
        pidfd,
        commands,
        status,
        stdout: Some(stdout),
        stderr: Some(stderr),
    })
}
impl ManagedProcess for LinuxProcess {
    fn id(&self) -> u32 {
        self.pid
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        let state = self.status.lock().unwrap();
        if state.exit.is_some() {
            return Ok(state.exit);
        }
        if let Some(error) = &state.error {
            return Err(io::Error::other(error.clone()));
        }
        Ok(None)
    }
    fn terminate(&mut self) -> io::Result<()> {
        if self.status.lock().unwrap().exit.is_some() {
            return Ok(());
        }
        self.commands
            .send(())
            .map_err(|_| io::Error::other("Process cleanup worker disconnected"))
    }
    fn owns_listener(&self, port: u16) -> io::Result<bool> {
        if self.exited()? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "SSH exited; waiting for process cleanup",
            ));
        }
        let result = owns_listener(self.pid, port);
        if self.exited()? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "SSH exited; waiting for process cleanup",
            ));
        }
        result
    }
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stdout.take().map(|f| Box::new(f) as _)
    }
    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stderr.take().map(|f| Box::new(f) as _)
    }
}
impl LinuxProcess {
    fn exited(&self) -> io::Result<bool> {
        let Some(fd) = &self.pidfd else {
            return Ok(true);
        };
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll references a live descriptor and one initialized pollfd.
        let result = unsafe { libc::poll(&mut poll, 1, 0) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(result > 0)
    }
}
impl Drop for LinuxProcess {
    fn drop(&mut self) {
        let _ = self.commands.send(());
    }
}

pub fn owns_listener(pid: u32, port: u16) -> io::Result<bool> {
    let entries = match fs::read_dir(format!("/proc/{pid}/fd")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let sockets: HashSet<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| fs::read_link(e.path()).ok())
        .filter_map(|p| {
            p.to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')
                .map(str::to_owned)
        })
        .collect();
    let table = match fs::read_to_string(format!("/proc/{pid}/net/tcp")) {
        Ok(table) => table,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let address = format!("0100007F:{port:04X}");
    Ok(table.lines().skip(1).any(|line| {
        let f: Vec<_> = line.split_whitespace().collect();
        f.len() > 9 && f[1] == address && f[3] == "0A" && sockets.contains(f[9])
    }))
}

/// Dispatch the internal service helper before GUI/askpass parsing.
pub fn run_helper_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--porter-supervise")) {
        return false;
    }
    // SAFETY: the internal helper exclusively owns descriptor 0, supplied by systemd.
    let mut control = unsafe { UnixStream::from_raw_fd(0) };
    let result = run_helper(&mut control);
    if let Err(error) = result {
        let _ = write_frame(&mut control, &Reply::Error(error.to_string()));
    }
    true
}
fn run_helper(control: &mut UnixStream) -> io::Result<()> {
    control.set_read_timeout(Some(START_TIMEOUT))?;
    control.set_write_timeout(Some(Duration::from_secs(2)))?;
    let launch: Launch = read_frame(control)?;
    let mut command = Command::new(OsString::from_vec(launch.program));
    command
        .args(launch.args.into_iter().map(OsString::from_vec))
        .env_clear()
        .envs(
            launch
                .env
                .into_iter()
                .map(|(k, v)| (OsString::from_vec(k), OsString::from_vec(v))),
        )
        .current_dir(OsString::from_vec(launch.cwd))
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    // SAFETY: setsid is async-signal-safe; no allocation or locks run after fork.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    write_frame(control, &Reply::Started(child.id()))?;
    control.set_read_timeout(Some(Duration::from_millis(50)))?;
    loop {
        if let Some(exit) = child.try_wait()? {
            write_frame(control, &Reply::Exited(exit.code().unwrap_or(-1)))?;
            return Ok(());
        }
        let mut byte = [0];
        match control.read(&mut byte) {
            Ok(_) => return Ok(()), // owner EOF or an explicit stop byte
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listener_belongs_to_the_actual_process() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(owns_listener(std::process::id(), port).unwrap());
        assert!(!owns_listener(0, port).unwrap());
    }
}
