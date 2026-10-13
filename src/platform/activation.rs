//! Per-configuration window activation, independent of the storage writer lock.
#[cfg(windows)]
#[path = "windows_activation.rs"]
mod implementation;
#[cfg(target_os = "macos")]
use super::macos::activation as implementation;
pub use implementation::*;
