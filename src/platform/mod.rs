//! OS-specific capabilities. No platform backend may pretend to own unsupported resources.
use std::{io, path::Path};
pub mod activation;
pub mod credentials;
pub fn show_startup_error(message: &str) {
    #[cfg(windows)]
    windows::show_startup_error(message);
    #[cfg(not(windows))]
    eprintln!("{message}");
}
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod windows;
pub fn atomic_replace(target: &Path, temp: &Path, backup: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::atomic_replace(target, temp, backup)
    }
    #[cfg(not(windows))]
    {
        let _ = (target, temp, backup);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Atomic configuration replacement is not implemented on this platform",
        ))
    }
}
