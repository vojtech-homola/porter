# Agent guidance

## Project scope and priorities

Porter is a personal internal tool intended only for its owner. Favor simple, practical
changes that serve the owner's current workflow. Keep the code understandable and avoid
engineering for hypothetical users or future requirements.

- Backward compatibility is not a requirement unless explicitly requested. Do not add
  compatibility layers, deprecated APIs, or migration machinery just to preserve old behavior.
- Keep documentation concise and useful. Detailed documentation, release notes, and broad
  user guides are unnecessary unless requested.
- Keep validation proportional to the change. Use focused checks for the affected behavior;
  avoid exhaustive test suites, elaborate test infrastructure, or excessive defensive checks
  for unlikely scenarios.
- Prefer direct implementations over generalized frameworks or speculative abstractions.
  Still fix clear correctness issues and take reasonable care with the owner's data and secrets.

## egui MCP setup

Porter supports UI inspection and interaction through `egui_mcp`. Use it to inspect widgets,
reproduce UI bugs, and verify changes in the running application.

The project-scoped Codex configuration is in `.codex/config.toml`:

```toml
[mcp_servers.egui]
command = 'egui-mcp'
args = []
```

The executable must be installed and available on the Codex host's PATH. The
extensionless command resolves `egui-mcp.exe` on Windows and `egui-mcp` on macOS.
Check it in PowerShell:

```powershell
Get-Command egui-mcp
```

Codex starts this server over STDIO; the server then attaches to Porter's inspection port.
After changing MCP configuration, restart Codex and check that the `egui` tools are available.

## Running Porter with inspection

From the repository root:

```powershell
$env:EGUI_INSPECTION = "1"
cargo run --features inspection
```

On macOS:

```sh
EGUI_INSPECTION=1 cargo run --features inspection
```

The existing `inspection` feature enables eframe inspection and AccessKit. The environment
variable enables the runtime listener at `127.0.0.1:5719`; it must be set for the Porter process,
not just the MCP server.

Porter allows only one instance. If an existing instance was launched without inspection,
exit it through the tray menu before relaunching. Launching a second instance only shows the
existing one. Closing the window may leave Porter running when "Minimize to tray" is enabled.

## Verifying the connection

1. Use `attach` with host `127.0.0.1` and port `5719`.
2. Use `query_tree` to read the current widgets.
3. Use `screenshot` to verify the rendered UI. Keep the window visible for this step.
4. Use `disconnect` when finished; this leaves Porter running.

A direct STDIO smoke test can verify the executable and app connection when the MCP tools
are unavailable in the current task. Report that separately from verifying that Codex has
loaded the configured tools.

If Porter reports access denied while loading its saved configuration, the sandbox may be
blocking its normal user configuration directory. Do not interpret the resulting empty UI
as missing user data or save over the configuration. A test of the normal desktop app needs
the appropriate execution permissions.

For connection checks, inspect the tree and capture screenshots without changing saved
settings or starting tunnels. Leave Porter open when the user asks to watch the test, and
do not terminate an instance that was already running before the test.
