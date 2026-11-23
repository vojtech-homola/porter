//! A separate supervisor owns each SSH process group and watches Porter's lifetime socket.
use crate::process::ManagedProcess;
use libproc::{
    bsd_info::BSDInfo,
    file_info::{ListFDs, pidfdinfo},
    net_info::SocketFDInfo,
    proc_pid::{listpidinfo, pidinfo},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::{
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
const MAX_FRAME: usize = 1024 * 1024;
const HELPER_ARG: &str = "--porter-supervise";

#[derive(Serialize, Deserialize)]
struct SpawnRequest {
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, Option<OsString>)>,
    cwd: Option<PathBuf>,
}
impl SpawnRequest {
    fn from_command(command: &Command) -> Self {
        Self {
            program: command.get_program().to_owned(),
            args: command.get_args().map(OsString::from).collect(),
            env: command
                .get_envs()
                .map(|(key, value)| (key.to_owned(), value.map(OsString::from)))
                .collect(),
            cwd: command.get_current_dir().map(Path::to_owned),
        }
    }
}
fn write_frame<T: Serialize>(stream: &mut UnixStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::other("SSH supervisor request exceeds 1 MiB"));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}
fn read_frame<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::other("SSH supervisor frame exceeds 1 MiB"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

pub struct MacProcess {
    supervisor: Child,
    control: UnixStream,
    ssh_pid: u32,
}
pub fn spawn(command: &mut Command) -> io::Result<MacProcess> {
    spawn_with_helper(command, &std::env::current_exe()?)
}
/// The executable must implement Porter’s internal supervisor mode.
pub fn spawn_with_helper(command: &mut Command, executable: &Path) -> io::Result<MacProcess> {
    let (mut control, supervisor_control) = UnixStream::pair()?;
    control.set_read_timeout(Some(Duration::from_secs(5)))?;
    control.set_write_timeout(Some(Duration::from_secs(5)))?;
    let input: OwnedFd = supervisor_control.into();
    let mut supervisor = Command::new(executable)
        .arg(HELPER_ARG)
        .env_remove("PORTER_AUTH_PIPE")
        .env_remove("PORTER_AUTH_TOKEN")
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let result = (|| {
        write_frame(&mut control, &SpawnRequest::from_command(command))?;
        let started: Result<u32, String> = read_frame(&mut control)?;
        started.map_err(io::Error::other)
    })();
    match result {
        Ok(ssh_pid) => Ok(MacProcess {
            supervisor,
            control,
            ssh_pid,
        }),
        Err(error) => {
            // EOF makes a started supervisor clean up its process group before exiting.
            drop(control);
            let _ = supervisor.wait();
            Err(error)
        }
    }
}
impl ManagedProcess for MacProcess {
    fn id(&self) -> u32 {
        self.ssh_pid
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        self.supervisor
            .try_wait()
            .map(|status| status.map(|s| s.code().unwrap_or(-1)))
    }
    fn terminate(&mut self) -> io::Result<()> {
        if self.supervisor.try_wait()?.is_some() {
            return Ok(());
        }
        // The supervisor reacts to EOF or a stop byte without blocking the UI worker.
        self.control.shutdown(Shutdown::Write)
    }
    fn owns_listener(&self, address: std::net::Ipv4Addr, port: u16) -> io::Result<bool> {
        owns_listener(self.ssh_pid, address, port)
    }
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.supervisor.stdout.take().map(|s| Box::new(s) as _)
    }
    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.supervisor.stderr.take().map(|s| Box::new(s) as _)
    }
}
impl Drop for MacProcess {
    fn drop(&mut self) {
        let _ = self.control.shutdown(Shutdown::Both);
        let _ = self.supervisor.wait();
    }
}

struct ProcessGroup(Child);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // SAFETY: the child was created as the leader of its own process group.
        unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}
fn supervise(mut control: UnixStream) -> io::Result<i32> {
    control.set_read_timeout(Some(Duration::from_secs(5)))?;
    control.set_write_timeout(Some(Duration::from_secs(5)))?;
    let request: SpawnRequest = read_frame(&mut control)?;
    let mut command = Command::new(request.program);
    command
        .args(request.args)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .process_group(0);
    for (key, value) in request.env {
        match value {
            Some(value) => {
                command.env(key, value);
            }
            None => {
                command.env_remove(key);
            }
        }
    }
    if let Some(cwd) = request.cwd {
        command.current_dir(cwd);
    }
    let mut group = match command.spawn() {
        Ok(child) => ProcessGroup(child),
        Err(error) => {
            write_frame(&mut control, &Err::<u32, _>(error.to_string()))?;
            return Err(error);
        }
    };
    write_frame(&mut control, &Ok::<_, String>(group.0.id()))?;
    control.set_read_timeout(None)?;
    control.set_nonblocking(true)?;
    loop {
        let mut byte = [0];
        match control.read(&mut byte) {
            Ok(_) => return Ok(0), // Stop or owner disconnect: ProcessGroup drops and cleans up.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        if let Some(status) = group.0.try_wait()? {
            return Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)));
        }
        thread::sleep(Duration::from_millis(20));
    }
}
/// Runs before GUI startup, so the supervisor never initializes AppKit or the configuration.
pub fn run_helper_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(HELPER_ARG)) {
        return false;
    }
    // SAFETY: Porter passes one owned UnixStream as the supervisor's standard input.
    let control = unsafe { UnixStream::from_raw_fd(0) };
    let code = match supervise(control) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("SSH supervisor: {error}");
            1
        }
    };
    std::process::exit(code);
}

pub fn owns_listener(pid: u32, address: std::net::Ipv4Addr, port: u16) -> io::Result<bool> {
    if pid == 0 {
        return Ok(false);
    }
    let info = pidinfo::<BSDInfo>(pid as i32, 0).map_err(|error| {
        // A process exiting between supervision and inspection is not an ownership failure.
        if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            io::Error::new(io::ErrorKind::WouldBlock, "SSH process has exited")
        } else {
            io::Error::other(error)
        }
    })?;
    if info.pbi_nfiles == 0 {
        return Ok(false);
    }
    let descriptors =
        listpidinfo::<ListFDs>(pid as i32, info.pbi_nfiles as usize).map_err(io::Error::other)?;
    for fd in descriptors {
        if fd.proc_fdtype != 2 {
            continue;
        } // PROX_FDTYPE_SOCKET
        let Ok(socket) = pidfdinfo::<SocketFDInfo>(pid as i32, fd.proc_fd) else {
            continue;
        };
        if socket.psi.soi_kind != 2 || socket.psi.soi_family != libc::AF_INET {
            continue;
        }
        // SAFETY: soi_kind identifies the TCP union member; AF_INET identifies the IPv4 address.
        let tcp = unsafe { socket.psi.soi_proto.pri_tcp };
        let local = unsafe { tcp.tcpsi_ini.insi_laddr.ina_46.i46a_addr4.s_addr };
        if tcp.tcpsi_state == 1
            && u16::from_be(tcp.tcpsi_ini.insi_lport as u16) == port
            && local.to_ne_bytes() == address.octets()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listener_requires_the_process_and_exact_loopback_address() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (loopback, any) = (
            std::net::Ipv4Addr::LOCALHOST,
            std::net::Ipv4Addr::UNSPECIFIED,
        );
        assert!(owns_listener(std::process::id(), loopback, port).unwrap());
        assert!(!owns_listener(0, loopback, port).unwrap());
        assert!(!owns_listener(std::process::id(), any, port).unwrap());
        let wildcard = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let wildcard = wildcard.local_addr().unwrap().port();
        assert!(!owns_listener(std::process::id(), loopback, wildcard).unwrap());
        assert!(owns_listener(std::process::id(), any, wildcard).unwrap());
    }
    #[test]
    fn owner_disconnect_kills_the_process_group() {
        let (mut owner, supervisor) = UnixStream::pair().unwrap();
        let worker = thread::spawn(move || supervise(supervisor));
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        write_frame(&mut owner, &SpawnRequest::from_command(&command)).unwrap();
        let started: Result<u32, String> = read_frame(&mut owner).unwrap();
        let pid = started.unwrap();
        drop(owner);
        assert_eq!(worker.join().unwrap().unwrap(), 0);
        assert!(pidinfo::<BSDInfo>(pid as i32, 0).is_err());
    }
}
