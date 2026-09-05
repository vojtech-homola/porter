//! Activation is per configuration; the storage worker separately owns the writer lock.
use eframe::egui;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
pub enum SingleInstanceStart {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    mutex: crate::platform::windows::KernelHandle,
    #[cfg(windows)]
    event: crate::platform::windows::KernelHandle,
}
pub struct SingleInstanceSignalPump {
    pending: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    #[cfg(windows)]
    _mutex: crate::platform::windows::KernelHandle,
}
fn namespace(path: &Path) -> String {
    let mut hash = 14695981039346656037u64;
    for byte in path
        .to_string_lossy()
        .to_lowercase()
        .replace('/', "\\")
        .bytes()
    {
        hash = (hash ^ byte as u64).wrapping_mul(1099511628211);
    }
    format!("Local\\Porter-{hash:016x}")
}
pub fn acquire(path: &Path) -> Result<SingleInstanceStart, String> {
    #[cfg(windows)]
    {
        use crate::platform::windows::{handle, wide};
        use windows_sys::Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::{CreateEventW, CreateMutexW, SetEvent},
        };
        let name = namespace(path);
        let raw =
            unsafe { CreateMutexW(std::ptr::null(), 0, wide(format!("{name}-mutex")).as_ptr()) };
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mutex =
            handle(raw).map_err(|e| format!("Cannot initialize single-instance guard: {e}"))?;
        let event = handle(unsafe {
            CreateEventW(
                std::ptr::null(),
                0,
                0,
                wide(format!("{name}-show")).as_ptr(),
            )
        })
        .map_err(|e| e.to_string())?;
        if existed {
            if unsafe { SetEvent(event.0) } == 0 {
                return Err(
                    "An instance exists but could not be activated. Use its tray icon.".into(),
                );
            }
            Ok(SingleInstanceStart::AlreadyRunning)
        } else {
            Ok(SingleInstanceStart::Primary(SingleInstanceGuard {
                mutex,
                event,
            }))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Single-instance activation is not implemented on this platform".into())
    }
}
impl SingleInstanceGuard {
    pub fn start_signal_pump(self, ctx: egui::Context) -> SingleInstanceSignalPump {
        let pending = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let p = pending.clone();
        let s = stop.clone();
        #[cfg(windows)]
        {
            let Self { mutex, event } = self;
            let worker = thread::spawn(move || {
                use windows_sys::Win32::{
                    Foundation::{WAIT_FAILED, WAIT_OBJECT_0},
                    System::Threading::WaitForSingleObject,
                };
                while !s.load(Ordering::Acquire) {
                    match unsafe { WaitForSingleObject(event.raw(), 100) } {
                        WAIT_OBJECT_0 => {
                            p.store(true, Ordering::Release);
                            ctx.request_repaint();
                        }
                        WAIT_FAILED => break,
                        _ => {}
                    }
                }
            });
            SingleInstanceSignalPump {
                pending,
                stop,
                worker: Some(worker),
                _mutex: mutex,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (ctx, p, s);
            SingleInstanceSignalPump {
                pending,
                stop,
                worker: None,
            }
        }
    }
}
impl SingleInstanceSignalPump {
    pub fn drain_show_requests(&self) -> usize {
        usize::from(self.pending.swap(false, Ordering::AcqRel))
    }
}
impl Drop for SingleInstanceSignalPump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn namespace_is_stable_and_configuration_specific() {
        assert_eq!(
            namespace(Path::new("C:/A/config.json")),
            namespace(Path::new("c:\\a\\config.json"))
        );
        assert_ne!(namespace(Path::new("C:/A")), namespace(Path::new("C:/B")));
    }
    #[cfg(windows)]
    #[test]
    fn second_launch_signals_the_existing_guard() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let SingleInstanceStart::Primary(first) = acquire(&p).unwrap() else {
            panic!("primary expected")
        };
        let pump = first.start_signal_pump(egui::Context::default());
        assert!(matches!(
            acquire(&p).unwrap(),
            SingleInstanceStart::AlreadyRunning
        ));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while pump.drain_show_requests() == 0 {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        drop(pump);
        assert!(matches!(
            acquire(&p).unwrap(),
            SingleInstanceStart::Primary(_)
        ));
    }
}
