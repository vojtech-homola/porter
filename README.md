# Porter

Porter manages SSH local port forwards from a Windows desktop window. It uses Rust,
egui, and the system OpenSSH client. The supported release is Windows x64.

## Install and connect

Extract the portable ZIP and run `porter.exe`. Install the Windows **OpenSSH Client**
optional feature first; `ssh -V` in PowerShell should report OpenSSH. Porter prefers
`%SystemRoot%\System32\OpenSSH\ssh.exe`, then searches absolute PATH directories.
It does not search the working directory. Windows OpenSSH 9.5 is the tested client.

1. Choose **Add remote**, then enter an SSH alias or a custom host and username.
2. Add a port. **Remote port** is the service on the SSH server's `127.0.0.1`;
   **Local port** is the port on this computer's `127.0.0.1`.
3. Choose **Start**. Review a new host's fingerprint against a trusted source.
4. Connect your client to `127.0.0.1:<Local port>` after the row says **Forwarding**.

Each forward occupies one table row. Edit its service label directly; use the row's
**…** menu for **Details**, **Copy local address**, and **Auto reconnect**.
**Remove port** is beside **Start** and is available when the tunnel is stopped.
Click a status to open its details. The remote's **…** menu contains editing,
**Forget password**, and remote removal. **Settings** contains **Refresh SSH config**
and **Close to tray**.

Forwarding confirms that the managed SSH process owns the local listener. It does
not confirm that the remote application is reachable or healthy. **Details** contains
the original SSH diagnostic tail and **Copy details**. Stop is asynchronous; a row
stays in Stopping if cleanup has not completed.

Use Tab/Shift+Tab to move between controls and Space/Enter to activate buttons.
Edit connection settings only while the remote's tunnels are stopped. Active remote
deletion requires confirmation and waits for process cleanup. Labels can be edited.
**Close to tray** makes the window close button hide Porter; use the tray's **Exit**
command for a normal shutdown. A second launch activates the existing window.

## Authentication and trust

Public keys are tried first. Load encrypted private keys into your OpenSSH agent
with `ssh-add PATH_TO_KEY`; verify available identities using `ssh-add -l`. Enabling
the Windows `ssh-agent` service is a separate administrator task. Porter does not
change service settings. Unencrypted IdentityFile keys are also supported by SSH.

Passwords are requested inside Porter for both custom hosts and aliases and saved
automatically in the configuration's `saved_passwords` field. Windows DPAPI encrypts
them for your Windows account. They survive restarting Porter on that account and
are scoped to the remote, target, and resolved host/user/port. Moving the file to
another computer or account may require entering the passwords again.
Leading and trailing spaces are preserved. Plaintext passwords never enter saved
configuration or child environment variables. They travel through a current-user-only local
named pipe, with a random attempt token and helper-process identity verification.
Use **Forget password** to remove the saved password and its memory cache.
Changing/removing a target clears its passwords too; editing a display label keeps
them. Stop cancels a pending prompt while preserving an already accepted password.
Existing configuration backups may retain older encrypted password entries.

Only one password is submitted per invocation. A wrong password removes the saved
credential, stops automatic retries, and requires explicit Retry. Multi-step keyboard-interactive/MFA and private
key passphrase prompts are unsupported: prepare those connections in a terminal or
agent. Jump/proxy hosts must use preconfigured noninteractive authentication. Their
helpers cannot obtain the destination password.

New-host fingerprints come from the actual SSH process and require **Accept** or
**Cancel**. OpenSSH writes accepted trust to its configured known-hosts file. Changed
keys are blocked. Verify a changed server identity independently before repairing
the appropriate known-hosts entry in a terminal. Porter never silently removes trust.

## SSH aliases

**Refresh SSH config** reloads discovery from the user's `.ssh/config`. Quoted names,
equals syntax, comments, Host/Match boundaries, Include globs, and nested Includes
are supported. Includes resolve from the SSH configuration directory, are processed
deterministically, and are bounded to 16 levels and 4 MiB. Discovery never executes
`Match exec`. Hostname values in the picker are hints, not effective connection data.
You can enter an alias directly when it is not listed. Discovery errors do not remove
saved remotes.

Start runs a bounded `ssh -G` preflight. This explicit operation may evaluate your
SSH configuration's `Match exec`. An alias with LocalForward, RemoteForward,
DynamicForward, or Tunnel settings is rejected. Create a separate connection-only
alias instead. Porter preserves SSH connection, identity, and jump/proxy settings
but disables backgrounding, connection sharing, and LocalCommand. It does not edit
your SSH configuration. Do not configure interactive commands inside ProxyCommand.

## Reconnect and deadlines

Automatic reconnect is **off by default** and can be enabled per port. Transient
network/startup failures retry after approximately 1, 2, 4, 8, and 16 seconds, with
20% jitter. Five failed retries exhaust the budget; manual Retry starts a new budget.
Sixty continuous seconds Forwarding resets it. Authentication, trust, configuration,
executable, local binding, and process-management errors stop automatic retries.
Each retry resolves the current SSH config again and gets a new attempt identity.
Stop, edit, removal, and exit cancel retry timers. All tunnels start stopped after
relaunch, including those configured for automatic reconnect.

SSH uses ConnectTimeout 15 seconds and keepalives every 15 seconds with three missed
replies. Porter bounds preflight to 10 seconds/1 MiB and startup to 30 seconds.
User prompts pause startup and have a separate 120-second deadline. Output is a
64 KiB tail with explicit truncation/collection messages. Exit waits for process
status and output EOF, with a two-second post-termination drain limit.

## Configuration and recovery

Porter uses the user configuration directory selected by `directories::ProjectDirs`
for `dev`, `Porter`, `Porter` (normally `%APPDATA%\Porter\Porter\config\config.json`).
The recovery error shows the actual path. For an isolated instance, use
`porter.exe --config C:\path\to\isolated-config.json`.

Schema 1 preserves valid legacy targets, labels, ports, IDs, and tray preferences.
The first migrated save retains an immutable `config.json.pre-v1.bak`. IDs have
persisted allocation counters and are never reused after deletion. To downgrade
to v0.1.1, exit Porter and restore the pre-migration backup first.

Writes are debounced by 400 ms on one ordered storage worker. The latest revision
remains unsaved until acknowledged. Failed saves remain visible; choose Retry or
make another edit to schedule a new attempt. Normal exit flushes the latest revision;
a failure offers Retry, Keep Porter open, or explicit Exit without saving.

An exclusive `.lock` sidecar prevents concurrent writers independently of window
activation. Saves flush a same-directory temporary file and use Windows atomic
replacement, keeping the preceding saved version in `.bak`. Replacement errors retain
temporary files and recovery artifacts. Never delete these while diagnosing a failed save.

Malformed, unreadable, unsupported, or invalid configuration opens **Recovery required**.
Tunnel starts and writes are blocked. Retry reloads it; Restore validates `.bak` before
using it. Reset requires confirmation and preserves the original as
`.recovery-original.bak`. Recovery refuses to overwrite a different existing recovery
original. An unreadable original must become readable before reset can preserve it.
No configuration writes occur from destructors or after a failed load.

## Build, test, and package

Install Rust through rustup and Visual Studio C++ Build Tools with the Windows SDK.
`rust-toolchain.toml` pins Rust 1.98.0. Build and test:

```powershell
cargo run --locked --bin porter
cargo fmt --all -- --check
cargo test --locked
cargo test --locked --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
python -m pip install -r tools/integration/requirements.txt
cargo build --locked --bin porter-integration
python tools/integration/run.py --driver target/debug/porter-integration.exe
cargo install cargo-audit --version 0.22.2 --locked
pwsh -File tools/audit-windows.ps1
pwsh -File tools/release.ps1
```

The integration harness creates disposable keys, users within a test SSH server,
known-hosts files, configuration, and loopback listeners. It uses the real Windows
OpenSSH client and Porter process/IPC backends. No tests use production remotes or
your saved Porter data, and required scenarios fail rather than silently skip.

The release command builds only `porter.exe`, with inspection disabled, and writes
a versioned Windows x64 ZIP plus SHA-256 checksums under `target/dist`. It does not
publish, sign, install, or configure automatic startup. Windows CI runs the same gates.

Artwork is generated from `assets/porter-icon.svg`. To regenerate checked-in PNG/ICO
files, run `npm install --prefix tools/assets`, then
`node tools/assets/generate-icons.cjs`. The executable embeds its icon and version
resources using the Windows SDK resource compiler.

For development inspection, see [AGENTS.md](AGENTS.md). Accessibility is enabled in
ordinary builds; the optional inspection listener is not part of portable releases.
See [the implementation and verification report](docs/implementation.md) for review
mapping, architecture, and acceptance evidence. Porter is licensed under MIT.
