# Porter

A small desktop app (Windows and macOS) for managing SSH port forwards. It runs your
system's OpenSSH client for you and shows the status of each tunnel.

## Requirements

- **Windows:** the OpenSSH Client optional feature (`ssh -V` should work).
- **macOS:** nothing extra; the built-in `/usr/bin/ssh` is used.

## Usage

1. **Add remote**: pick an alias from `~/.ssh/config` or enter a host and username.
2. Add a port and set the direction with the arrow:
   - **→** (`ssh -L`): a remote port becomes reachable on this computer.
   - **←** (`ssh -R`): a local port becomes reachable on the server.
3. **Start**. Accept the host fingerprint the first time if it matches what you expect.
4. When the row says **Forwarding**, connect to `127.0.0.1:<port>`.

Good to know:

- Keys from your SSH agent are tried first. Passwords are asked for in Porter and
  saved securely (DPAPI on Windows, Keychain on macOS). **Forget password** removes them.
- MFA and key passphrase prompts aren't supported; use `ssh-add` for encrypted keys.
- Auto reconnect is off by default and can be turned on per port in the **…** menu.
- With **Close to tray** on, closing the window hides Porter. Quit from the tray icon.
- **Start at login** launches Porter when you sign in. It starts hidden in the tray if
  **Close to tray** is on; otherwise its window opens. Tunnels are not started automatically.
- Config is stored in `%APPDATA%\Porter\Porter\config\config.json` (Windows) or
  `~/Library/Application Support/dev.Porter.Porter/config.json` (macOS).
  Use `--config <path>` to run with a different file.

## Build

Install Rust via rustup (the version is pinned in `rust-toolchain.toml`). On Windows you
also need Visual Studio C++ Build Tools; on macOS, `xcode-select --install`.

```sh
cargo build --release
```

VS Code tasks: **deploy_win** installs to `~/.local/bin`; **package_win** makes the
portable Windows ZIP. **deploy_mac** (or `bash scripts/deploy_macos.sh`) builds an
ad-hoc signed `~/Applications/Porter.app` and registers it with macOS for Spotlight
and Finder. Quit the installed Porter through its tray menu before deploying.
For a bundle without installing, run `bash scripts/bundle_macos.sh`; it creates
`target/macos.noindex/Porter.app`. This uses local ad-hoc signing, without
Developer ID signing or notarization.

Checks:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
```

More details: [docs/implementation.md](docs/implementation.md). UI inspection setup:
[AGENTS.md](AGENTS.md). MIT licensed.
