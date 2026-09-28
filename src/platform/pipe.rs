//! Windows-only bounded local IPC. Nonblocking server I/O makes cancellation independent
//! of a client that connects and never completes its request.
use super::windows::{KernelHandle, handle, wide};
use crate::auth::Secret;
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};
const MAX_FRAME: usize = 16 * 1024;
pub use PipeServer as Server;
pub fn endpoint() -> io::Result<String> {
    Ok(format!(r"\\.\pipe\porter-{}", super::random_token()?))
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
pub struct PipeServer {
    handle: KernelHandle,
}
impl PipeServer {
    pub fn client_pid(&self) -> io::Result<u32> {
        let mut pid = 0;
        if unsafe { GetNamedPipeClientProcessId(self.handle.0, &mut pid) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(pid)
        }
    }
    pub fn new(name: &str) -> io::Result<Self> {
        let mut token = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = handle(token)?;
        let mut size = 0;
        unsafe {
            GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut size);
        }
        let mut data = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                data.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let user = unsafe { &*data.as_ptr().cast::<TOKEN_USER>() };
        let mut sid = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid_string = unsafe {
            let mut len = 0;
            while *sid.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(sid, len));
            LocalFree(sid.cast());
            s
        };
        let descriptor = wide(format!("D:P(A;;GA;;;{sid_string})"));
        let mut sd = std::ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                descriptor.as_ptr(),
                1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                32768,
                32768,
                0,
                &attrs,
            )
        };
        let result = handle(pipe);
        unsafe {
            LocalFree(sd);
        }
        result.map(|handle| Self { handle })
    }
    pub fn receive(&self, cancel: &AtomicBool) -> io::Result<Option<Vec<u8>>> {
        let ok = unsafe { ConnectNamedPipe(self.handle.0, std::ptr::null_mut()) };
        if ok == 0 {
            match unsafe { GetLastError() } {
                ERROR_PIPE_LISTENING => {
                    pause(cancel, Instant::now() + Duration::from_secs(1))?;
                    return Ok(None);
                }
                ERROR_PIPE_CONNECTED => {}
                e => {
                    unsafe {
                        DisconnectNamedPipe(self.handle.0);
                    }
                    return Err(io::Error::from_raw_os_error(e as i32));
                }
            }
        }
        match self.read_line(cancel, Instant::now() + Duration::from_secs(5)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => {
                unsafe {
                    DisconnectNamedPipe(self.handle.0);
                }
                Err(e)
            }
        }
    }
    fn read_line(&self, cancel: &AtomicBool, deadline: Instant) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        loop {
            let mut byte = 0;
            let mut count = 0;
            let ok = unsafe {
                ReadFile(
                    self.handle.0,
                    &mut byte,
                    1,
                    &mut count,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 && count == 1 {
                if byte == b'\n' {
                    return Ok(bytes);
                }
                bytes.push(byte);
                if bytes.len() > MAX_FRAME {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Authentication frame exceeds 16 KiB",
                    ));
                }
            } else {
                let error = unsafe { GetLastError() };
                if ok == 0 && error != ERROR_NO_DATA && error != ERROR_PIPE_LISTENING {
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
                pause(cancel, deadline)?;
            }
        }
    }
    pub fn respond(&self, secret: Option<&[u8]>, cancel: &AtomicBool) -> io::Result<()> {
        let result = (|| {
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Authentication canceled",
                ));
            }
            let mut bytes = vec![if secret.is_some() { b'1' } else { b'0' }];
            if let Some(secret) = secret {
                if secret.len() > 4096 || secret.contains(&b'\n') || secret.contains(&b'\r') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Password must be a single line of at most 4096 bytes",
                    ));
                }
                bytes.extend_from_slice(secret);
            }
            bytes.push(b'\n');
            let bytes = Secret::from_bytes(bytes);
            let mut offset = 0;
            let deadline = Instant::now() + Duration::from_secs(5);
            while offset < bytes.bytes().len() {
                if cancel.load(Ordering::Acquire) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Authentication canceled",
                    ));
                }
                let mut count = 0;
                let slice = &bytes.bytes()[offset..];
                let ok = unsafe {
                    WriteFile(
                        self.handle.0,
                        slice.as_ptr(),
                        slice.len() as u32,
                        &mut count,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                offset += count as usize;
                if count == 0 {
                    pause(cancel, deadline)?;
                }
            }
            // Wait for acknowledgment before disconnecting so buffered reply bytes are not lost.
            let _ = self.read_line(cancel, deadline)?;
            Ok(())
        })();
        unsafe {
            DisconnectNamedPipe(self.handle.0);
        }
        result
    }
}
pub fn request(name: &str, bytes: &[u8]) -> io::Result<Secret> {
    if !name.starts_with(r"\\.\pipe\porter-") || bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid helper request",
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(name) {
            Ok(p) => break p,
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    pipe.write_all(bytes)?;
    pipe.write_all(b"\n")?;
    let mut reply = vec![];
    while reply.len() <= MAX_FRAME {
        let mut byte = [0u8];
        pipe.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        reply.push(byte[0]);
    }
    pipe.write_all(b"ack\n")?;
    let reply = Secret::from_bytes(reply);
    if reply.bytes().first() != Some(&b'1') || reply.bytes().len() > MAX_FRAME {
        return Err(io::Error::other("Authentication canceled or unsupported"));
    }
    Ok(Secret::from_bytes(reply.bytes()[1..].to_vec()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pipe_round_trip_preserves_secret() {
        let name = format!(
            r"\\.\pipe\porter-test-{}",
            super::super::windows::random_token().unwrap()
        );
        let server = PipeServer::new(&name).unwrap();
        let t = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            loop {
                if let Some(bytes) = server.receive(&cancel).unwrap() {
                    assert_eq!(bytes, b"request");
                    server.respond(Some(b"  password  "), &cancel).unwrap();
                    break;
                }
            }
        });
        let result = request(&name, b"request").unwrap();
        assert_eq!(result.bytes(), b"  password  ");
        t.join().unwrap();
    }
}
