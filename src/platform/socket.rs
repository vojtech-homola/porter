//! Bounded, cancellable askpass transport over current-user Unix sockets.
use crate::auth::Secret;
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const MAX_FRAME: usize = 16 * 1024;

pub fn endpoint() -> io::Result<String> {
    Ok(super::linux::runtime_directory()?
        .join(format!("auth-{}", &super::random_token()?[..32]))
        .to_string_lossy()
        .into_owned())
}

pub fn peer(stream: &UnixStream) -> io::Result<(u32, u32)> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    // SAFETY: cred is a correctly sized, writable SO_PEERCRED buffer.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if cred.pid <= 0 || len as usize != std::mem::size_of_val(&cred) {
        return Err(io::Error::other("Invalid authentication peer"));
    }
    Ok((cred.uid, cred.pid as u32))
}

fn owner_peer(stream: &UnixStream) -> io::Result<u32> {
    let (uid, pid) = peer(stream)?;
    if uid != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Authentication peer belongs to another account",
        ));
    }
    Ok(pid)
}

pub struct Server {
    listener: UnixListener,
    path: PathBuf,
    client: Mutex<Option<UnixStream>>,
}
impl Server {
    pub fn new(name: &str) -> io::Result<Self> {
        let path = PathBuf::from(name);
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path,
            client: Mutex::new(None),
        })
    }
    pub fn receive(&self, cancel: &AtomicBool) -> io::Result<Option<Vec<u8>>> {
        let (mut stream, _) = match self.listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                pause(cancel, Instant::now() + Duration::from_secs(1))?;
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        owner_peer(&stream)?;
        stream.set_nonblocking(true)?;
        let request = read_line(&mut stream, cancel, Instant::now() + Duration::from_secs(5))?;
        *self.client.lock().unwrap() = Some(stream);
        Ok(Some(request))
    }
    pub fn client_pid(&self) -> io::Result<u32> {
        owner_peer(
            self.client
                .lock()
                .unwrap()
                .as_ref()
                .ok_or_else(|| io::Error::other("No authentication peer"))?,
        )
    }
    pub fn respond(&self, secret: Option<&[u8]>, cancel: &AtomicBool) -> io::Result<()> {
        let mut stream = self
            .client
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| io::Error::other("No authentication peer"))?;
        let mut response = vec![if secret.is_some() { b'1' } else { b'0' }];
        if let Some(secret) = secret {
            if secret.len() > 4096 || secret.contains(&b'\n') || secret.contains(&b'\r') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Password must be one line of at most 4096 bytes",
                ));
            }
            response.extend_from_slice(secret);
        }
        response.push(b'\n');
        let response = Secret::from_bytes(response);
        write_all(
            &mut stream,
            response.bytes(),
            cancel,
            Instant::now() + Duration::from_secs(5),
        )
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn pause(cancel: &AtomicBool, deadline: Instant) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Authentication canceled",
        ));
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Authentication IPC timed out",
        ));
    }
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}
fn read_line(
    stream: &mut UnixStream,
    cancel: &AtomicBool,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    let mut bytes = vec![];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Authentication canceled",
            ));
        }
        let mut byte = [0];
        match stream.read(&mut byte) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Authentication peer disconnected",
                ));
            }
            Ok(_) if byte[0] == b'\n' => return Ok(bytes),
            Ok(_) => {
                bytes.push(byte[0]);
                if bytes.len() > MAX_FRAME {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Authentication frame exceeds 16 KiB",
                    ));
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                pause(cancel, deadline)?
            }
            Err(e) => return Err(e),
        }
    }
}
fn write_all(
    stream: &mut UnixStream,
    mut bytes: &[u8],
    cancel: &AtomicBool,
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Authentication canceled",
            ));
        }
        match stream.write(bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Authentication peer disconnected",
                ));
            }
            Ok(n) => bytes = &bytes[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                pause(cancel, deadline)?
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
pub fn request(name: &str, bytes: &[u8]) -> io::Result<Secret> {
    let path = PathBuf::from(name);
    if path.parent() != Some(super::linux::runtime_directory()?.as_path())
        || !path
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"auth-"))
        || bytes.len() > MAX_FRAME
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid helper request",
        ));
    }
    let mut stream = UnixStream::connect(path)?;
    owner_peer(&stream)?;
    stream.set_nonblocking(true)?;
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    write_all(&mut stream, bytes, &cancel, deadline)?;
    write_all(&mut stream, b"\n", &cancel, deadline)?;
    let reply = Secret::from_bytes(read_line(
        &mut stream,
        &cancel,
        Instant::now() + Duration::from_secs(125),
    )?);
    if reply.bytes().first() != Some(&b'1') {
        return Err(io::Error::other("Authentication canceled or unsupported"));
    }
    Ok(Secret::from_bytes(reply.bytes()[1..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_peer_can_be_canceled_and_socket_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        let server = Server::new(path.to_str().unwrap()).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let client = UnixStream::connect(&path).unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let worker = std::thread::spawn(move || server.receive(&c));
        cancel.store(true, Ordering::Release);
        assert_eq!(
            worker.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        drop(client);
        assert!(!path.exists());
    }
    #[test]
    fn round_trip_keeps_spaces_and_rejects_oversized_frames() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client.write_all(b"  password  \n").unwrap();
        assert_eq!(
            read_line(
                &mut server,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1)
            )
            .unwrap(),
            b"  password  "
        );
        client.write_all(&vec![b'x'; MAX_FRAME + 1]).unwrap();
        assert_eq!(
            read_line(
                &mut server,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1)
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(owner_peer(&client).unwrap(), std::process::id());
    }
}
