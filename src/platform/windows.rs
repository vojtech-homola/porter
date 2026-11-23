use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW};

use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
};
pub struct KernelHandle(pub HANDLE);
impl KernelHandle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}
// SAFETY: uniquely owned kernel handles can be transferred to another thread. All uses borrow
// the owner, and Drop closes exactly once; no thread receives an unowned raw handle.
unsafe impl Send for KernelHandle {}
impl Drop for KernelHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
pub fn handle(h: HANDLE) -> io::Result<KernelHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(KernelHandle(h))
    }
}
pub struct WindowsProcess {
    child: Child,
    job: KernelHandle,
}
impl Drop for WindowsProcess {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.0, 1);
        }
    }
}
pub fn spawn(command: &mut Command) -> io::Result<WindowsProcess> {
    let job = handle(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) })?;
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    let mut child = command.spawn()?;
    if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
        let e = io::Error::last_os_error();
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let result = (|| {
        let snapshot = handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut ok = unsafe { Thread32First(snapshot.0, &mut entry) };
        while ok != 0 {
            if entry.th32OwnerProcessID == child.id() {
                let thread =
                    handle(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) })?;
                if unsafe { ResumeThread(thread.0) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            ok = unsafe { Thread32Next(snapshot.0, &mut entry) };
        }
        Err(io::Error::other("Cannot find suspended SSH primary thread"))
    })();
    if let Err(e) = result {
        unsafe {
            TerminateJobObject(job.0, 1);
        }
        let _ = child.wait();
        return Err(e);
    }
    Ok(WindowsProcess { child, job })
}
impl crate::process::ManagedProcess for WindowsProcess {
    fn id(&self) -> u32 {
        self.child.id()
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        self.child
            .try_wait()
            .map(|s| s.map(|s| s.code().unwrap_or(-1)))
    }
    fn terminate(&mut self) -> io::Result<()> {
        if unsafe { TerminateJobObject(self.job.0, 1) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    fn owns_listener(&self, address: std::net::Ipv4Addr, port: u16) -> io::Result<bool> {
        owns_listener(self.child.id(), address, port)
    }
    fn take_stdout(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        self.child.stdout.take().map(|s| Box::new(s) as _)
    }
    fn take_stderr(&mut self) -> Option<Box<dyn std::io::Read + Send>> {
        self.child.stderr.take().map(|s| Box::new(s) as _)
    }
}
pub fn owns_listener(pid: u32, address: std::net::Ipv4Addr, port: u16) -> io::Result<bool> {
    use windows_sys::Win32::{NetworkManagement::IpHelper::*, Networking::WinSock::AF_INET};
    let mut size = 0;
    unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
    }
    for _ in 0..3 {
        let mut memory = vec![0u32; (size as usize).div_ceil(4)];
        let result = unsafe {
            GetExtendedTcpTable(
                memory.as_mut_ptr().cast(),
                &mut size,
                0,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if result == 122 {
            continue;
        }
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let table = memory.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
        // SAFETY: API-filled buffer is u32-aligned and its size is checked before forming rows.
        let count = unsafe { (*table).dwNumEntries } as usize;
        if 4 + count * std::mem::size_of::<MIB_TCPROW_OWNER_PID>() > memory.len() * 4 {
            return Err(io::Error::other("Invalid TCP table size"));
        }
        let rows = unsafe {
            std::slice::from_raw_parts(
                std::ptr::addr_of!((*table).table).cast::<MIB_TCPROW_OWNER_PID>(),
                count,
            )
        };
        return Ok(rows.iter().any(|r| {
            r.dwOwningPid == pid
                && u16::from_be(r.dwLocalPort as u16) == port
                && r.dwLocalAddr.to_ne_bytes() == address.octets()
        }));
    }
    Err(io::Error::other("TCP table changed repeatedly"))
}
pub fn random_token() -> io::Result<String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 32];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!("System RNG failed: {status}")));
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub fn parent_pid(pid: u32) -> io::Result<u32> {
    let snapshot = handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut ok = unsafe { Process32FirstW(snapshot.raw(), &mut entry) };
    while ok != 0 {
        if entry.th32ProcessID == pid {
            return Ok(entry.th32ParentProcessID);
        }
        ok = unsafe { Process32NextW(snapshot.raw(), &mut entry) };
    }
    Err(io::Error::other(
        "Authentication helper process no longer exists",
    ))
}
pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}
pub fn show_startup_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // Both UTF-16 buffers live through the synchronous dialog call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("Porter cannot start").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
pub fn atomic_replace(target: &Path, temp: &Path, backup: &Path) -> io::Result<()> {
    let target_w = wide(target);
    let temp_w = wide(temp);
    let backup_w = wide(backup);
    // All paths are on the same volume. Preserve backup and temporary files on every error.
    let ok = unsafe {
        if target.exists() {
            ReplaceFileW(
                target_w.as_ptr(),
                temp_w.as_ptr(),
                backup_w.as_ptr(),
                0,
                std::ptr::null(),
                std::ptr::null(),
            )
        } else {
            MoveFileExW(temp_w.as_ptr(), target_w.as_ptr(), MOVEFILE_WRITE_THROUGH)
        }
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::ManagedProcess;
    #[test]
    fn suspended_child_resumes_and_exit_is_observed() {
        let mut c = Command::new("cmd.exe");
        c.args(["/D", "/C", "exit 7"]);
        let mut p = spawn(&mut c).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if let Some(code) = p.try_wait().unwrap() {
                assert_eq!(code, 7);
                break;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    #[test]
    fn listener_requires_matching_pid() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let loopback = std::net::Ipv4Addr::LOCALHOST;
        assert!(owns_listener(std::process::id(), loopback, port).unwrap());
        assert!(!owns_listener(0, loopback, port).unwrap());
    }
}
