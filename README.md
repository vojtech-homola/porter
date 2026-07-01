# Porter

Porter is a small Windows-first desktop utility for managing SSH local port forwarding from one
central place. It is built with [egui](https://github.com/emilk/egui) through `eframe`.

Porter can add remotes from your `~/.ssh/config` or from a custom host/IP address, then manage
remote-service-port to local-client-port tunnels with the system `ssh` client. Passwords entered
for custom remotes are kept in memory for the current app session and are not written to the Porter
config file.

## Getting Started

```powershell
cargo run
```

To expose the UI tree to an external `egui_mcp` server when one is available, start Porter with
egui inspection enabled:

```powershell
$env:EGUI_INSPECTION = "1"
cargo run --features inspection
```

## Project Layout

- `Cargo.toml` - Rust package manifest and dependencies.
- `src/main.rs` - Native egui application entry point.
- `src/app.rs` - Main UI and application orchestration.
- `src/config.rs` - Saved Porter configuration.
- `src/ssh_config.rs` - SSH config discovery and parsing.
- `src/tunnel.rs` - SSH process and local port management.
- `src/tray.rs` - Windows tray icon integration.
- `assets/porter-icon.svg` - Source artwork for the Porter bottle icon.
