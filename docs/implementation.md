# Platform implementation

The shared UI, tunnel state machine, reconnect policy, preflight, authentication
protocol, and output capture serve both Windows and Ubuntu 26.04 GNOME. Platform
backends live under `src/platform`; the shared process and storage interfaces
remain the boundary.

- Windows retains Job Object process containment, named-pipe authentication,
  DPAPI credentials, atomic file replacement, and `tray-icon`.
- Linux selects X11 explicitly for XWayland. `ksni` provides GNOME AppIndicator
  menus and availability notifications; losing the tray restores a hidden window.
- A Linux transient systemd user service owns every invocation. The internal
  helper receives command/environment data on a private socket pair, reports the
  actual SSH PID, and exits when the owner disconnects. systemd kills the cgroup
  with a one-second termination deadline. Monitoring runs on workers, and process
  ownership is retained until the service and descendants are gone.
- Readiness matches the actual SSH process's socket descriptors to its IPv4
  loopback listener in `/proc`. A pidfd distinguishes process exit during cleanup
  from listener errors.
- Linux authentication uses bounded Unix-socket framing, random attempt tokens,
  peer UID/PID checks, and direct-parent verification before releasing a password.
- Linux activation uses a private runtime socket and a separate locked guard file
  per normalized configuration path. Configuration writer locking remains separate.
- Linux credentials use an ordered Secret Service worker, configuration/credential
  identity binding, and generation checks that discard stale load/save results
  after Forget. Tests use in-memory completions without the owner's keyring.
- Linux saves flush the previous version into a temporary backup, replace `.bak`,
  then rename the flushed new configuration, syncing the directory between stages.
  Errors preserve recovery artifacts.

Build, deployment, and inspection commands are in the README. Icon generation uses
`scripts/generate_icons.py` with Pillow; no CI workflows or integration harness are
required to build or run Porter.

Validation on Ubuntu 26.04 GNOME covered local unit/UI tests, strict Clippy, release
builds, Linux and Windows dependency audits, and Windows cross-compilation checks.
Disposable SSH/keyring fixtures covered passwords, keys, agents, trust changes,
proxy authentication, reconnect, persistence, cancellation, and forced termination.
Additional native checks exercised process/session cleanup, authentication peer
rejection, unavailable keyring behavior, tray Show/Exit and loss, activation,
clipboard copying, keyboard navigation, accessible controls, and 1x/2x rendering.
Deployment was checked in isolated paths with spaces and a custom Cargo target
directory, including a failed build preserving the installed binary.

Native Windows execution must still be verified on Windows.
An assistive-technology walkthrough and visual checks of live authentication dialogs
remain manual acceptance items; inspection of accessible widgets alone is not that
full walkthrough.
