//! Native process, authentication, activation, and storage capabilities.
pub mod activation;
pub mod autostart;
#[cfg(windows)]
pub mod credentials;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "macos")]
pub use macos::socket as auth_transport;
#[cfg(target_os = "macos")]
pub use macos::{atomic_replace, parent_pid, random_token, show_startup_error};
#[cfg(windows)]
pub use pipe as auth_transport;
#[cfg(windows)]
pub use windows::{atomic_replace, parent_pid, random_token, show_startup_error};
