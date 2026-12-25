# Porter

A small desktop app (Windows and macOS) for managing SSH port forwards. It runs your
system's OpenSSH client for you and shows the status of each tunnel.

## Install

**Windows x64** · PowerShell

```powershell
irm https://raw.githubusercontent.com/vojtech-homola/porter/main/install.ps1 | iex
```

**macOS on Apple Silicon** · Terminal

```sh
curl -fsSL https://raw.githubusercontent.com/vojtech-homola/porter/main/install.sh | bash
```

Run as your normal user with Porter closed. On Windows, enable **OpenSSH Client**
in Optional Features first. macOS includes OpenSSH.

The [Windows](install.ps1) and [macOS](install.sh) installers verify the signature
and checksum of the [latest release](https://github.com/vojtech-homola/porter/releases/latest)
and open Porter. Reinstalling keeps your settings and saved passwords.

On Windows, press the Windows key, type **Porter** and press Enter. The Start
menu shortcut opens `%USERPROFILE%\.local\bin\porter.exe` without needing
`PATH` changes. The macOS app at `~/Applications/Porter.app` is ad-hoc signed
and unnotarized.

## Updates

Open **Settings → Check for updates**. You can also enable automatic
checks every 24 hours. Download the update, stop your tunnels and finish any
edits, then choose **Install and restart**. Porter restores the previous version
if the new one fails to start.

From a terminal, run `porterupdate` or `porter update`. The command checks for a
newer release and asks the running app to quit after verification. Close any
copies using `--config` first. The helper finishes installation and restarts
Porter after the command exits. Add `~/.local/bin` to your `PATH` if needed.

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
- With **Close to tray** on, closing the window hides Porter. On macOS, the Dock icon
  also disappears. Reopen Porter from Finder or choose **Show Porter** in the menu bar.
  Choose **Exit Porter** from the tray or menu bar to quit.
- **Start at login** launches Porter when you sign in. It starts hidden in the tray if
  **Close to tray** is on; otherwise its window opens. Tunnels are not started automatically.
- Config is stored in `%APPDATA%\Porter\Porter\config\config.json` (Windows) or
  `~/Library/Application Support/dev.Porter.Porter/config.json` (macOS).
  Use `--config <path>` to run with a different file.

## Build

Install Rust via rustup (the version is pinned in `rust-toolchain.toml`). On Windows you
also need Visual Studio C++ Build Tools; on macOS, `xcode-select --install`.

```sh
cargo build --locked --release
```

The **deploy_win** VS Code task installs to `~/.local/bin` and adds Porter to the
Start menu. **package_win** makes the portable Windows ZIP.
**deploy_mac** (or `bash scripts/deploy_macos.sh`) builds an
ad-hoc signed `~/Applications/Porter.app` and registers it with macOS for Spotlight
and Finder. Quit the installed Porter through its tray menu before deploying.
For a bundle without installing, run `bash scripts/bundle_macos.sh`; it creates
`target/macos.noindex/Porter.app`. This uses local ad-hoc signing, without
Developer ID signing or notarization.

CI checks Windows and macOS on pull requests targeting `main` and on every
push to `main`. You can also run **Actions → CI** manually or check locally.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
```

## Releases

Run **Actions → Release** manually to build both ZIPs, test the installers
with valid and damaged packages, and test signing with a disposable key.
You can download the artifacts from the run without publishing a release.

For publishing, open **Settings → Environments → release** on GitHub. Under
**Environment secrets**, set `PORTER_UPDATE_KEY` to the Ed25519 private key in
PKCS#8 PEM format matching [the public key](assets/update-key.pem).
Only the publish job on a version tag uses this environment.
Keep the private key outside Git. Commit the version in `Cargo.toml` and
`Cargo.lock`, then push a matching tag such as `0.3.0` without a `v` prefix.
The release workflow verifies the tag, builds and checks both packages, then
publishes them with `SHA256SUMS` signed for the app (`.sig`) and installers (`.ssh`).

More details: [docs/implementation.md](docs/implementation.md). UI inspection setup:
[AGENTS.md](AGENTS.md). MIT licensed.
