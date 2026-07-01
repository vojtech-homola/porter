use std::sync::{Arc, Mutex};

use eframe::egui;

pub enum SingleInstanceStart {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

pub struct SingleInstanceGuard {
    platform: platform::SingleInstanceGuard,
}

pub struct SingleInstanceSignalPump {
    pending_shows: Arc<Mutex<usize>>,
    _platform: platform::SingleInstanceSignalPump,
}

impl SingleInstanceGuard {
    pub fn start_signal_pump(self, ctx: egui::Context) -> SingleInstanceSignalPump {
        let pending_shows = Arc::new(Mutex::new(0));
        let platform = self
            .platform
            .start_signal_pump(ctx, Arc::clone(&pending_shows));

        SingleInstanceSignalPump {
            pending_shows,
            _platform: platform,
        }
    }
}

impl SingleInstanceSignalPump {
    pub fn drain_show_requests(&self) -> usize {
        self.pending_shows
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default()
    }
}

pub fn acquire() -> Result<SingleInstanceStart, String> {
    platform::acquire().map(|start| match start {
        platform::SingleInstanceStart::Primary(platform) => {
            SingleInstanceStart::Primary(SingleInstanceGuard { platform })
        }
        platform::SingleInstanceStart::AlreadyRunning => SingleInstanceStart::AlreadyRunning,
    })
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use eframe::egui;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE,
    };

    const MUTEX_NAME: &str = "Local\\PorterSingleInstanceMutex";
    const SHOW_EVENT_NAME: &str = "Local\\PorterShowExistingInstance";

    pub enum SingleInstanceStart {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    pub struct SingleInstanceGuard {
        mutex: KernelHandle,
        show_event: KernelHandle,
    }

    pub struct SingleInstanceSignalPump {
        _mutex: KernelHandle,
    }

    pub fn acquire() -> Result<SingleInstanceStart, String> {
        let mutex = create_mutex(MUTEX_NAME)?;
        let already_running = last_error() == ERROR_ALREADY_EXISTS;

        if already_running {
            match create_event(SHOW_EVENT_NAME) {
                Ok(show_event) => {
                    if let Err(error) = set_event(&show_event) {
                        eprintln!("{error}");
                    }
                }
                Err(error) => eprintln!("{error}"),
            }
            Ok(SingleInstanceStart::AlreadyRunning)
        } else {
            let show_event = create_event(SHOW_EVENT_NAME)?;
            Ok(SingleInstanceStart::Primary(SingleInstanceGuard {
                mutex,
                show_event,
            }))
        }
    }

    impl SingleInstanceGuard {
        pub fn start_signal_pump(
            self,
            ctx: egui::Context,
            pending_shows: Arc<Mutex<usize>>,
        ) -> SingleInstanceSignalPump {
            let Self { mutex, show_event } = self;

            thread::spawn(move || {
                loop {
                    match wait_for_event(&show_event) {
                        WAIT_OBJECT_0 => {
                            if let Ok(mut pending) = pending_shows.lock() {
                                *pending += 1;
                            }
                            ctx.request_repaint();
                        }
                        WAIT_FAILED => break,
                        _ => {}
                    }
                }
            });

            SingleInstanceSignalPump { _mutex: mutex }
        }
    }

    struct KernelHandle(HANDLE);

    unsafe impl Send for KernelHandle {}

    impl Drop for KernelHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn create_event(name: &str) -> Result<KernelHandle, String> {
        let name = wide_null(name);
        let handle = unsafe { CreateEventW(ptr::null(), 0, 0, name.as_ptr()) };
        kernel_handle(handle, "create single-instance show event")
    }

    fn create_mutex(name: &str) -> Result<KernelHandle, String> {
        let name = wide_null(name);
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        kernel_handle(handle, "create single-instance mutex")
    }

    fn set_event(event: &KernelHandle) -> Result<(), String> {
        let result = unsafe { SetEvent(event.0) };
        if result == 0 {
            Err(format!(
                "could not signal existing Porter instance: Windows error {}",
                last_error()
            ))
        } else {
            Ok(())
        }
    }

    fn wait_for_event(event: &KernelHandle) -> u32 {
        unsafe { WaitForSingleObject(event.0, INFINITE) }
    }

    fn kernel_handle(handle: HANDLE, action: &str) -> Result<KernelHandle, String> {
        if handle.is_null() {
            Err(format!("{action}: Windows error {}", last_error()))
        } else {
            Ok(KernelHandle(handle))
        }
    }

    fn last_error() -> u32 {
        unsafe { GetLastError() }
    }

    fn wide_null(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }
}

#[cfg(not(windows))]
mod platform {
    use std::sync::{Arc, Mutex};

    use eframe::egui;

    pub enum SingleInstanceStart {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    pub struct SingleInstanceGuard;

    pub struct SingleInstanceSignalPump;

    pub fn acquire() -> Result<SingleInstanceStart, String> {
        Ok(SingleInstanceStart::Primary(SingleInstanceGuard))
    }

    impl SingleInstanceGuard {
        pub fn start_signal_pump(
            self,
            _ctx: egui::Context,
            _pending_shows: Arc<Mutex<usize>>,
        ) -> SingleInstanceSignalPump {
            SingleInstanceSignalPump
        }
    }
}
