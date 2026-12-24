use eframe::egui;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_core_services::{kAEReopenApplication, kCoreEventClass};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSObject};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
pub enum SingleInstanceStart {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}
pub struct SingleInstanceGuard {
    _lock: File,
    listener: UnixListener,
    path: PathBuf,
}
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
pub struct SingleInstanceSignalPump {
    pending: Arc<AtomicBool>,
    reopen: Option<Retained<PorterReopenHandler>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

// Finder and Spotlight send a reopen event to the running app instead of launching
// a second process. Handle just that event so winit keeps its application delegate.
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = (Arc<AtomicBool>, egui::Context)]
    struct PorterReopenHandler;

    impl PorterReopenHandler {
        #[unsafe(method(handleReopen:withReplyEvent:))]
        fn handle_reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let (pending, ctx) = self.ivars();
            pending.store(true, Ordering::Release);
            ctx.request_repaint();
        }
    }
);

pub fn acquire(path: &Path) -> Result<SingleInstanceStart, String> {
    acquire_in(
        path,
        &super::runtime_directory().map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn acquire_in(path: &Path, runtime: &Path) -> io::Result<SingleInstanceStart> {
    let digest = super::namespace(path)?;
    let name = &digest[..32];
    let socket = runtime.join(format!("{name}.sock"));
    let lock = super::private_file(
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true),
    )
    .open(runtime.join(format!("{name}.lock")))?;
    match lock.try_lock() {
        Ok(()) => {
            match fs::remove_file(&socket) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let listener = UnixListener::bind(&socket)?;
            fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            Ok(SingleInstanceStart::Primary(SingleInstanceGuard {
                _lock: lock,
                listener,
                path: socket,
            }))
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match UnixStream::connect(&socket) {
                    Ok(mut client) => {
                        client.set_write_timeout(Some(Duration::from_millis(200)))?;
                        client.write_all(b"show\n")?;
                        return Ok(SingleInstanceStart::AlreadyRunning);
                    }
                    Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                    Err(e) => {
                        return Err(io::Error::other(format!(
                            "Porter is running but could not be activated: {e}. Use its tray icon."
                        )));
                    }
                }
            }
        }
        Err(e) => Err(io::Error::other(e)),
    }
}
impl SingleInstanceGuard {
    pub fn start_signal_pump(self, ctx: egui::Context) -> SingleInstanceSignalPump {
        let pending = Arc::new(AtomicBool::new(false));
        let reopen = MainThreadMarker::new().map(|mtm| {
            let handler = PorterReopenHandler::alloc(mtm).set_ivars((pending.clone(), ctx.clone()));
            // SAFETY: NSObject's init takes no arguments. The selector above accepts
            // both descriptors and the pump keeps the handler alive until removal.
            unsafe {
                let handler: Retained<PorterReopenHandler> = msg_send![super(handler), init];
                NSAppleEventManager::sharedAppleEventManager()
                    .setEventHandler_andSelector_forEventClass_andEventID(
                        &handler,
                        sel!(handleReopen:withReplyEvent:),
                        kCoreEventClass,
                        kAEReopenApplication,
                    );
                handler
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (pending.clone(), stop.clone());
        let worker = thread::spawn(move || {
            while !s.load(Ordering::Acquire) {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        // Activation clients close immediately; Darwin retains the UID after
                        // disconnect but no longer provides LOCAL_PEERPID.
                        if super::socket::peer_uid(&stream)
                            .is_ok_and(|uid| uid == unsafe { libc::geteuid() })
                        {
                            p.store(true, Ordering::Release);
                            ctx.request_repaint();
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
            drop(self);
        });
        SingleInstanceSignalPump {
            pending,
            reopen,
            stop,
            worker: Some(worker),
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
        if self.reopen.is_some() {
            NSAppleEventManager::sharedAppleEventManager()
                .removeEventHandlerForEventClass_andEventID(kCoreEventClass, kAEReopenApplication);
        }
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
    fn competing_launches_have_one_primary() {
        let dir = tempfile::tempdir().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let barrier = barrier.clone();
                let runtime = dir.path().to_owned();
                thread::spawn(move || {
                    barrier.wait();
                    acquire_in(&runtime.join("config"), &runtime).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, SingleInstanceStart::Primary(_)))
                .count(),
            1
        );
    }
    #[test]
    fn second_launch_activates_and_stale_socket_is_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let stale = dir.path().join(format!(
            "{}.sock",
            &super::super::namespace(&path).unwrap()[..32]
        ));
        drop(UnixListener::bind(&stale).unwrap());
        let SingleInstanceStart::Primary(guard) = acquire_in(&path, dir.path()).unwrap() else {
            panic!()
        };
        let pump = guard.start_signal_pump(egui::Context::default());
        assert!(matches!(
            acquire_in(&path, dir.path()).unwrap(),
            SingleInstanceStart::AlreadyRunning
        ));
        let deadline = Instant::now() + Duration::from_secs(2);
        while pump.drain_show_requests() == 0 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        drop(pump);
        assert!(matches!(
            acquire_in(&path, dir.path()).unwrap(),
            SingleInstanceStart::Primary(_)
        ));
    }
}
