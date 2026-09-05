# Porter 0.2.0 implementation and verification report

Review baseline: `70e93d97b682ba556abc79ead3621d85213f569a` (0.1.1).
Implementation target: Windows x64, Rust 1.98.0, egui/eframe 0.36, system OpenSSH.
Local verification date: 2026-09-05.

## Result and review order

The implementation replaces UI-owned processes and direct configuration writes with
command-driven supervision and ordered storage. Runtime state and credentials never
enter the configuration schema. The UI consumes snapshots; process polling, SSH
configuration resolution, authentication IPC, discovery, and disk writes run on workers.
Ordinary threads and bounded channels are used; no async runtime was introduced.

Review the changes in the following six units. Shared integration tests exercise the
assembled application; the source changes are available in the working tree for review.
No release was published and no production remote or saved Porter configuration was
used by the acceptance fixtures.

### 1. Configuration and credential identity

[config.rs](../src/config.rs) defines schema 1, validated nonzero IDs, checked persistent
allocation counters, independent destination/username validation, nonzero ports, and
validated migration. Existing valid IDs, labels, targets, ports, expansion state, and
tray preferences survive migration. A deleted ID is not allocated again.

[storage.rs](../src/storage.rs) owns an exclusive sidecar file lock for the store's
lifetime. Its load outcomes distinguish Missing, Loaded, and RecoveryRequired. Invalid
or unreadable input blocks writes and starts. The Windows replacement backend uses a
flushed same-directory temporary file and `ReplaceFileW`, retaining `.bak` and temporary
artifacts after failure. Migration preserves an immutable `.pre-v1.bak`. Validated restore
and confirmed reset preserve the original in `.recovery-original.bak` before replacement.
There is no destructor save. Failure to locate the user config directory also fails
closed rather than silently selecting the current directory.

Authentication is attached to a tunnel key, an immutable resolved endpoint, and an
attempt ID. Stop/removal/replacement invalidate pending requests; target edits forget
credentials. A queued Start is immediately represented as active until the worker
acknowledges it, preventing an edit/removal race before the first process snapshot.
The resolved hostname, username, and SSH port are fixed as command-line options for
the actual invocation after preflight.

Evidence: storage corruption/Drop preservation, competing writer, migration backup,
interrupted replacement, restore validation, unreadable primary, allocation exhaustion,
invalid destinations, duplicate IDs, and stale/replacement prompt tests. The live
malformed-file UI test retained the exact SHA-256 hash after normal close.

### 2. Process supervision

[tunnel.rs](../src/tunnel.rs) owns the lifecycle state machine and injectable time;
[process.rs](../src/process.rs) provides the process interface and bounded incremental
output capture. [platform/windows.rs](../src/platform/windows.rs) creates SSH suspended,
assigns it to a kill-on-close job, then resumes its primary thread. Containment failure
rejects startup. Listener readiness requires the managed PID's IPv4-loopback TCP
listener, not a failed port probe. The job contains SSH helpers and proxy processes.

The supervisor retains status plus original diagnostics, tolerates invalid UTF-8, and
keeps a 64 KiB stderr tail. Live diagnostics are coalesced at 100 ms; final output is
published on completion. Exit requires process status and output completion, with a
two-second drain bound after termination. Incomplete preflight output cannot authorize
a connection. Poll/kill failures retain ownership and expose cleanup state. The UI never
waits for SSH exit. Active polling is 100 ms; idle supervision blocks on its command
channel instead of repainting continuously.

[ssh.rs](../src/ssh.rs) resolves the executable, builds delimiter-safe arguments, and
validates bounded `ssh -G` output. Inherited local/remote/dynamic forwards and Tunnel
mode are rejected. Backgrounding and multiplexing are disabled, LocalCommand is
disabled, and `ClearAllForwardings=no` is explicit. Identity and connection settings,
including jump/proxy settings, remain OpenSSH's responsibility. Preflight is bounded
to ten seconds, startup to thirty, and user prompts to 120; SSH connection/keepalive
defaults match the implementation plan.

Evidence: fake process/time tests cover both stderr/exit orderings, delayed descendant
EOF, listener ownership, startup/prompt deadlines, poll/termination failure, cancellation,
and retry timing. Real OpenSSH tests verify forwarding, occupied ports, configuration
overrides, remote-service unavailability, bounded Stop, and forced application termination.

### 3. Authentication and reconnect

[auth.rs](../src/auth.rs) owns in-memory secrets and prompt classification.
Passwords now persist in `saved_passwords` in the state file using account-scoped
Windows DPAPI, following the later request for password persistence.
[credentials.rs](../src/credentials.rs) binds ciphertext to the remote, configured
target, and effective endpoint. The supervisor publishes encrypted updates through
the existing ordered save flow. Forget, target changes, removal, and authentication
failure remove the corresponding saved entry. Old configuration files load with an
empty password list. The persistence integration scenario starts six fresh processes to check saving, restart without prompting, Forget, re-entry, and rejected-password removal. The DPAPI/state-file round-trip and stale-publication tests cover whitespace, endpoint binding, corruption, and cancellation.
Corrupt or unavailable account keys produce a visible error
and allow a new password prompt without discarding the encrypted recovery data.
[platform/pipe.rs](../src/platform/pipe.rs) uses a local named pipe with a current-user
DACL, remote-client rejection, unpredictable attempt tokens, bounded frames, and
cancellation-aware I/O. Password delivery additionally verifies that the helper's
parent is the managed SSH process. This rejects an intermediary SSH process's password
request even when its hostname and username match the destination. Tokens and pipe
metadata may enter the environment; passwords do not.

The same executable runs helper mode before GUI/configuration initialization. Secret
buffers have no Debug/Serialize implementation and use best-effort volatile clearing.
Passwords retain whitespace and are submitted at most once per invocation. Wrong
passwords invalidate the cached credential and suspend retries. Unsupported passphrase
or multi-step prompts return actionable explanations. The password text field clears
egui undo history and masks accessibility values.

Unknown-host identity and fingerprint prompts come from the actual SSH attempt. Accept
returns `yes` to OpenSSH, which records trust itself. Changed keys fail with remediation
instructions. Jump hosts may enroll trust through Porter but require noninteractive
authentication; destination passwords are not sent to their helpers.

Reconnect is persisted per port and defaults off. It uses five retries at 1/2/4/8/16
seconds with 20% jitter, resets after sixty continuous seconds Listening, and stops on
permanent errors. Every retry gets a fresh attempt and reruns preflight. Stop cancels
timers. Restart never restores running state.

Evidence: the disposable SSH harness uses generated host/client keys, a generated-key
agent, a local test server, isolated known-hosts files, and fixture configuration. It
covers alias/custom passwords, key/agent authentication, exact whitespace, wrong
passwords, trust enrollment/cancel/changed keys, jump-host password rejection, jump-host
key authentication, reconnect with a session credential, and forced termination.

### 4. Discovery, persistence, and UI

[ssh_config.rs](../src/ssh_config.rs) handles quoting, equals syntax, comments, Host/Match
boundaries, deterministic Include globs, cycles, recursion and total-input bounds. It
never executes `Match exec` for discovery. Conditional hostnames remain hints. Refresh
and direct alias entry work independently of existing saved remotes.

`PersistenceState` in [storage.rs](../src/storage.rs) is a pure coordinator with injected
time. It debounces edits by 400 ms, tracks monotonically increasing revisions, preserves
newer edits while an older save is in progress, and accepts only the matching save
acknowledgment. Idle frames do not retry failures. Normal close flushes the latest
revision and offers Retry/Keep open/Exit without saving on failure.

[app.rs](../src/app.rs), [app/dialogs.rs](../src/app/dialogs.rs), and [ui.rs](../src/ui.rs)
provide remote and port editing, details/copy, retry, forget password, copy local address,
recovery controls, active deletion confirmation, stable row/dialog IDs, contextual
button names, accessible field labels, status text, and margins/wrapping for long names.
AccessKit is enabled in the ordinary build. Errors from storage, discovery, actions,
and tray setup remain separate. Closing to tray is named explicitly. Activation has
cancellation and join ownership; tray callbacks have bounded queues and are cleared
when the controller is dropped.

Evidence: default-build AccessKit tests verify contextual Start controls, field-label
relationships, readable status, and masked passwords. Live inspection verified the
720×460 and 980×620 layouts, Tab/Enter opening the editor, validation feedback, and
distinct recovery actions. A live fixture file-sharing lock forced replacement failure:
the UI accepted an Add port edit, displayed unsaved state, remained responsive, blocked
normal close, then saved and closed after the lock was released and Retry was selected.

### 5. Structure and assets

Win32 calls are under [platform](../src/platform); the domain configuration, persistence
coordinator, authentication state, and lifecycle policy do not require Win32 APIs.
Unsupported native capabilities return explicit errors. Unsafe kernel-handle ownership
and thread transfer are documented at their owners.

The SVG remains the source artwork. [generate-icons.cjs](../tools/assets/generate-icons.cjs)
generates the checked-in PNG and ICO files; runtime rasterization was removed.
[build.rs](../build.rs) compiles the executable icon/version resource using the Windows
SDK. Package metadata now describes Porter, the version is 0.2.0, and both the toolchain
and minimum Rust version are pinned to 1.98. Formatting and strict Clippy are release gates.

### 6. Release validation

[windows.yml](../.github/workflows/windows.yml) runs formatting, locked default and
all-feature tests, strict Clippy, required disposable SSH integration, a Windows
dependency audit, and portable packaging. [release.ps1](../tools/release.ps1) builds the
Windows x64 executable with inspection disabled and creates a ZIP with README, MIT
license, and SHA-256 checksums. It performs no publication, installation, signing, update,
or automatic-startup configuration. [README](../README.md) documents operation, recovery,
SSH prerequisites, authentication/trust, restrictions, reconnect, tray behavior, and builds.

## Findings mapped to implementation and acceptance

Tests named below are repository tests in the linked modules, not temporary
characterization scripts. The integration scenarios are defined in
[run.py](../tools/integration/run.py) and use [the Rust driver](../src/bin/porter-integration.rs).

| Finding | Implementation | Acceptance evidence |
|---|---|---|
| R01 failed load overwrites data | [ConfigStore](../src/storage.rs), [recovery UI](../src/app.rs) | `failed_load_cannot_save_or_write_on_drop`; live malformed-file hash unchanged on close |
| R02 truncating saves | [replacement backend](../src/platform/windows.rs), [store](../src/storage.rs) | `interrupted_replacement_retains_backup_and_temporary_then_restores`, immutable migration backup test |
| R03 exit loses diagnostics | [supervisor](../src/tunnel.rs) | `exit_waits_for_stderr_and_preserves_late_error`, `stderr_eof_does_not_finalize_a_live_process` |
| R04 hidden/unbounded stderr | [OutputCapture](../src/process.rs), [supervisor](../src/tunnel.rs) | `output_is_published_before_eof`, `captures_bounded_tail_and_invalid_encoding`, bounded descendant drain test |
| R05 repaint/deadlines | [supervisor worker](../src/tunnel.rs) | fake-time startup/prompt deadline tests; change-driven snapshot wake and idle blocking receive |
| R06 false running status | [PID listener check](../src/platform/windows.rs) | `listener_requires_matching_pid`, `readiness_requires_owned_listener`; real bind/unavailable scenarios |
| R07 inherited SSH modes | [SSH options/preflight](../src/ssh.rs) | `rejects_inherited_forwards`; real forwards/settings/jump-key scenarios |
| R08 blocking/abandoned cleanup | [job owner](../src/platform/windows.rs), [supervisor](../src/tunnel.rs) | `kill_and_poll_failure_retain_ownership`; real bounded Stop and forced-termination scenarios |
| R09 mixed authentication/trust | [AuthBroker](../src/auth.rs) | prompt-classifier tests; real key/agent/password/cancel/changed-key scenarios |
| R10 password trimming | [Secret](../src/auth.rs) | `whitespace_is_preserved`; server accepts the exact leading/trailing-space password |
| R11 password environment | [broker](../src/auth.rs), [pipe](../src/platform/pipe.rs) | real agent/password/jump-password scenarios; token/pipe-only invocation environment; no plaintext secret serialization |
| R12 stale prompt/ID reuse | [IDs](../src/config.rs), [attempts](../src/tunnel.rs) | `late_answer_cannot_satisfy_a_replacement_prompt`, Stop prompt invalidation, persistent allocation tests |
| R13 invalid loaded data | [validation](../src/config.rs) | duplicate IDs, zero/invalid ports, unsupported schema, missing identity, destination and counter tests |
| R14 discovery parsing | [parser](../src/ssh_config.rs) | equals/quotes, Match boundary, sorted Includes, cycle/depth/size bounds and nonexecuted Match exec tests |
| R15 accessibility | [widgets](../src/ui.rs), [default features](../Cargo.toml) | `ordinary_build_exposes_contextual_controls_and_status`, masked-password tree test; live keyboard/tree/layout inspection |
| R16 synchronous persistence | [worker/coordinator](../src/storage.rs) | debounce/matching revision/stale save/shutdown failure tests; live locked-file failure and successful retry |
| R17 competing writers | [store lock](../src/storage.rs), [activation](../src/platform/activation.rs) | `exclusive_writer_is_enforced`, `worker_can_retry_after_lock_owner_exits`, second-launch signal test |

## Validation scope and remaining platform limits

- The local default and all-feature suites contain **66 passing tests**, with no ignored
  tests. Strict Clippy passes with warnings denied. The exact pinned 1.98.0 toolchain
  was installed and used; earlier incremental checks used a stable toolchain reporting
  the same compiler version.
- All **16 disposable OpenSSH scenarios pass**: alias password, custom password,
  configured backgrounding/sharing overrides, key, agent, wrong password, canceled trust,
  changed host key, unmanaged forwards, occupied local port, unavailable remote service,
  automatic reconnect, jump-password rejection, key-authenticated jump host, and forced
  termination. The agent fixture never starts or changes the system agent service.
- Regenerating the PNG/ICO assets with the pinned renderer produced byte-identical files.
- The portable ZIP contains `porter.exe`, `README.md`, `LICENSE`, and `SHA256SUMS.txt`.
  Every internal checksum was verified. The PE header is AMD64, executable resources
  report 0.2.0, and a release-build window opened and closed normally with an isolated
  configuration. Setting `EGUI_INSPECTION` did not open an inspection listener in that
  release build.
- The Windows audit scans Cargo's resolved Windows graph, including tests and inspection
  features: **178 registry packages, no reported advisories**. The graph and source
  lockfile hash are generated by [audit-windows.ps1](../tools/audit-windows.ps1).
- The full cross-platform lockfile still contains `quick-xml 0.39.4` through the Linux
  `zbus_xml` dependency, affected by
  [RUSTSEC-2026-0194](https://rustsec.org/advisories/RUSTSEC-2026-0194) and
  [RUSTSEC-2026-0195](https://rustsec.org/advisories/RUSTSEC-2026-0195), plus unsupported
  GTK maintenance warnings. These packages are absent from the Windows build graph.
  `webbrowser`, `event-listener`, and the Wayland scanner chain were updated to patched
  versions. No advisory IDs are globally suppressed. A future Linux port must resolve
  the remaining dependency advisories before release.
- Native UI inspection used an isolated `--config` path and port 5720. Its restricted
  environment reported an unavailable user SSH directory; that is not evidence of
  missing user data. The harness never used the real user's remotes, keys, known_hosts,
  or Porter configuration. Existing app instances were not terminated for verification.
- Hosted GitHub Actions execution has not been triggered by this local task. OS-level
  screen-reader usability, multi-monitor DPI transitions, and tray-menu mouse gestures
  have not been independently certified; the normal accessibility tree, keyboard
  controls, native activation signal, tray ownership code, and isolated close/save paths
  are covered as described above.
- Plaintext secrets are cleared on release of their owning buffers; persisted copies
  are encrypted with Windows DPAPI. This does
  not promise protection against a compromised process, OS paging, or crash dumps.
  MFA, startup automation, installers, signing, an updater,
  alternative forwarding types, and non-Windows platform implementations remain outside
  this release's scope.
