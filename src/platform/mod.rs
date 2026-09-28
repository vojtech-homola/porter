//! OS-specific capabilities. No platform backend may pretend to own unsupported resources.
use std::{io, path::Path};
pub mod activation;
pub mod credentials;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod socket;
#[cfg(target_os = "linux")]
pub use linux::{parent_pid, random_token};
#[cfg(windows)]
pub use pipe as auth_transport;
#[cfg(target_os = "linux")]
pub use socket as auth_transport;
#[cfg(windows)]
pub use windows::{parent_pid, random_token};
#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("Porter supports Windows and Linux");
pub fn show_startup_error(message: &str) {
    #[cfg(windows)]
    windows::show_startup_error(message);
    #[cfg(target_os = "linux")]
    linux::show_startup_error(message);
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
    #[cfg(target_os = "linux")]
    linux::atomic_replace(target, temp, backup)
}
