# Platform implementation

Porter supports Windows x64 and macOS. The UI, tunnel state machine, reconnect policy,
preflight, authentication protocol, and output capture use the process and storage
interfaces backed by `src/platform`.

- Windows Job Objects contain SSH processes and their descendants. macOS uses a
  separate supervisor and process groups; disconnecting Porter's lifetime socket
  kills the group. Helpers that create a new session are outside that group.
- Named pipes on Windows and owner-only Unix sockets on macOS carry authentication
  requests with attempt tokens and helper-process
  identity verification.
- DPAPI protects Windows passwords. An ordered macOS Keychain worker stores passwords
  under configuration, identity, and random-reference keys and rejects stale results
  after Forget. Native authorization runs separately from tunnel supervision.
- A Windows mutex/event or macOS locked Unix socket provides single-instance activation,
  independently of the configuration writer lock.
- Atomic file replacement preserves the preceding configuration in `.bak`
  and retains recovery artifacts on failure.
- macOS checks the SSH process's TCP socket descriptors through libproc before showing
  Forwarding. Files use mode `0600` and new configuration directories use `0700`.
- `tray-icon` provides Show and Exit commands in the Windows tray or macOS menu bar.

Build, deployment, and inspection commands are in the README and AGENTS.md.
Cross-compilation does not exercise native UI or process behavior.
