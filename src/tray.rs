#[derive(Clone, Copy)]
pub enum TrayCommand {
    Show,
    Exit,
    #[cfg(target_os = "linux")]
    Unavailable,
    #[cfg(target_os = "linux")]
    Available,
}
#[cfg(windows)]
#[path = "tray_windows.rs"]
mod implementation;
#[cfg(target_os = "linux")]
#[path = "tray_linux.rs"]
mod implementation;
pub use implementation::TrayController;
