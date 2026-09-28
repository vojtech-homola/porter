//! Per-configuration window activation; independent of the storage writer lock.
#[cfg(windows)]
#[path = "windows_activation.rs"]
mod implementation;
#[cfg(target_os = "linux")]
use super::linux::activation as implementation;
pub use implementation::*;
