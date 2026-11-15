# Setup and MCP connections

[Documentation index](../README.md#documentation)

## Build and connect

Install Rust stable and the platform prerequisites:

- **Windows 10+:** the MSVC Rust toolchain and Microsoft C++ Build Tools with the
  MSVC linker and Windows SDK. Windows is the primary target and the only platform
  with manual desktop validation so far (see [Validation status](development.md#validation-status)).
- **macOS (experimental):** Xcode Command Line Tools. Grant Accessibility permission
  to the application launching the server before launch. Automatic permission prompts
  are disabled in this server. Scaled/Retina displays are unsupported in v1;
  even an unscaled single display remains experimental and manually unverified.
- **Linux/X11 (experimental):** an accessible X11 desktop session and native
  libxkbcommon development files. On Ubuntu/Debian install them with
  `sudo apt-get install libxkbcommon-dev`. Enigo 0.6.1 depends on xkbcommon 0.9
  even with its default `x11rb` backend. This backend does not require `libxdo`
  development libraries; those are needed only if selecting the alternative
  `xdo` backend. Wayland is excluded; running under XWayland does not imply
  control of the whole desktop.

From the repository root:

```sh
cargo build --release --locked
```

Both CLI clients launch the same executable over standard MCP stdio, with no
arguments, API keys, or client-specific server flags. (For clients that can only
register an HTTP URL, see [Streamable HTTP](#streamable-http-local).) Run the client on the computer whose
cursor you want to control, with access to its desktop session.

### Codex CLI

Register the release executable in PowerShell:

```powershell
codex mcp add kernel-mouse-move -- "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
codex mcp get kernel-mouse-move
```

This adds a user-level entry in `~/.codex/config.toml`. Alternatively, add this
table manually to that file, or to `.codex/config.toml` in a trusted project:

```toml
[mcp_servers.kernel-mouse-move]
command = "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
args = []
```

Start a new Codex session and use `/mcp` to check the connection and available tools.
See the [official Codex MCP setup guide](https://developers.openai.com/codex/mcp).

### Claude Code CLI

Register the executable for your user account:

```powershell
claude mcp add --transport stdio --scope user kernel-mouse-move -- "C:/path/to/KMM/target/release/kernel-mouse-move.exe"
claude mcp get kernel-mouse-move
```

Start a new Claude Code session and use `/mcp` to check the connection. To share
the setup with a project instead, use `--scope project`; Claude Code writes a
`.mcp.json` entry and asks users to approve the project server. A JSON configuration
for Claude Code or other clients using `mcpServers` looks like this:

```json
{
  "mcpServers": {
    "kernel-mouse-move": {
      "command": "C:/path/to/KMM/target/release/kernel-mouse-move.exe",
      "args": []
    }
  }
}
```

Replace the placeholder with your absolute executable path. On macOS/Linux use
`/path/to/KMM/target/release/kernel-mouse-move` without `.exe`. The client owns the
local stdio connection; stdio mode takes no arguments and starts no HTTP service.
Stdout carries MCP traffic and diagnostics go to stderr.
If OS input initialization fails, the MCP handshake still works; tools return the
stored initialization error. Check desktop access and permissions, then restart
the server after correcting the problem.

See the [official Claude Code MCP setup guide](https://code.claude.com/docs/en/mcp).
On macOS/Linux, use the executable path without `.exe` in either CLI command or
configuration. Do not share a machine-specific absolute path as a portable project
configuration; each developer must point it at their own build.

In either client, begin with: **"Use kernel-mouse-move to report my cursor position
and screen dimensions."** Then try a move within the reported bounds. The client
may request tool approval according to its own permissions settings.

The server negotiates MCP versions rather than detecting client names. Tool inputs
use object schemas; results include structured JSON and equivalent JSON text for
clients that consume text content. Automated tests check protocol behavior, not
authenticated model sessions in either CLI.

Local integration checks used Claude Code 2.1.306 (registration and MCP health
check: connected) and Codex CLI 0.163.0 (registration and configuration inspection).
These checks used temporary settings and did not register the server in your
normal client configuration. Model-driven mouse actions have not been tested in
either client.

### Optional Windows desktop tools

Add `--desktop` to the executable arguments to enable window discovery, activation,
and screenshots without starting a browser:

```powershell
.\target\release\kernel-mouse-move.exe --desktop
.\target\release\kernel-mouse-move.exe --http --desktop
```

`--browser-cdp-port PORT` also enables desktop tools alongside browser observation
and verified clicks. Both modes register Ctrl+Alt+F9; registration failure stops
startup. The hotkey disables further input until restart. Capture requires Windows
10 version 1903+ and Windows Graphics Capture support; unavailable capture does not
disable window discovery or mouse tools. See the [window and browser guide](browser.md#desktop-window-tools)
for explicit window IDs, capture limits, and the recommended workflow.

Only one process can register Ctrl+Alt+F9. If multiple Codex clients launch desktop
stdio instances, another instance fails with `Hot key is already registered`
(`os error 1409`). Stop the duplicate KMM instance, start one shared server with
`--http --desktop`, and point each client at it:

```powershell
codex mcp add kernel-mouse-move --url http://127.0.0.1:3789/mcp
```

Restart the MCP connection after changing its configuration. The HTTP server must
remain running; this does not install a service or automatic startup task.

## Streamable HTTP (local)

Some desktop clients, such as Cindy, can only register an MCP server by URL. For
those, start the server yourself in HTTP mode instead of letting a client launch it:

```powershell
kernel-mouse-move --http                 # http://127.0.0.1:3789/mcp
kernel-mouse-move --http --port 4000     # another port; 0 picks a free one
kernel-mouse-move --help
```

To keep HTTP mode independent of a disposable build or test terminal, start it
from the repository root in PowerShell:

    Start-Process -FilePath (Resolve-Path .\target\release\kernel-mouse-move.exe).Path -ArgumentList '--http' -WindowStyle Hidden

This starts a separate process; it does not install a service or configure startup.
An instance attached to a temporary test terminal may stop when that terminal ends.

With no arguments the server still speaks stdio exactly as before. `--port` is only
valid with `--http`; unknown or malformed arguments exit with status 2 and print the
usage on stderr. If the port is busy the server prints `Cannot listen on
127.0.0.1:PORT: ...` and exits with status 1. After binding, it prints the real
endpoint on stderr (useful with `--port 0`), for example:

```text
Streamable HTTP MCP endpoint: http://127.0.0.1:3789/mcp
```

Stdout stays empty in HTTP mode. Leave the process running while the client uses it
and stop it with Ctrl+C.

### Registering in Cindy

Add a Streamable HTTP MCP server in Cindy's MCP settings with the URL
`http://127.0.0.1:3789/mcp` (use the port you chose, and prefer `127.0.0.1` over
`localhost`: only the IPv4 loopback address is bound). No headers, token, or API key
are needed or checked. Registration was confirmed in Cindy's UI, but Cindy's model
integration is only partly validated; see [Cindy results](development.md#cindy). If Cindy
sends an `Origin` header (see below) the server refuses it.

### Security

The endpoint has no authentication. Anything that can connect to it controls your
mouse and can use any desktop/browser tools you enabled, including window images.
Use it only with trusted local clients on a machine you control.

- **Loopback only.** It binds `127.0.0.1` and there is no option to bind other
  interfaces, so it is not reachable from the LAN.
- **Host check (DNS rebinding).** rmcp's default `Host` allowlist (`localhost`,
  `127.0.0.1`, `::1`) is kept: a request whose `Host` names anything else gets 403.
- **Origin check.** Requests carrying an `Origin` header get 403, with no allowed
  origins. Browsers attach `Origin` to cross-origin `POST` requests, which is how a
  web page would send MCP calls; ordinary desktop and CLI clients typically do not
  send it. There is no CORS support, so cross-site pages cannot call the endpoint. A
  client that runs inside a browser or webview and sends `Origin` will therefore be refused.
- These checks stop web pages. They do not stop a malicious program running as a
  local user, which can reach loopback and send no `Origin`.

### Lifecycle differences from stdio

All HTTP sessions share one input thread, so mouse operations from every session
run one at a time. One extra request can wait; further requests get the busy error
whichever session sent them.

Closing a client does not stop the server (over stdio, closing stdin does). What
stops input in HTTP mode:

- **MCP cancellation** (`notifications/cancelled`) stops that request's remaining input.
- **Deleting a session** (HTTP `DELETE`, which rmcp's official client sends when it
  closes) stops that session's running or queued input at once; other sessions are
  not affected. rmcp 3.7.0 by itself would let a deleted session's running handler
  continue while it drains for up to 5 s, long enough for a whole move, so KMM
  cancels it explicitly after rmcp accepts the `DELETE`.
- **Ctrl+C** stops input immediately, then shuts the HTTP server down, waiting up to
  3 s for open streams. Killing the process also stops everything.
- **A dropped connection alone** (no cancellation, no `DELETE`) does not cancel an
  in-flight request in rmcp's session mode, as far as the rmcp 3.7.0 source shows: a
  move already started runs to completion (at most 5 s) and its result is discarded.
  Idle sessions expire after 5 minutes. This case is not covered by tests.
  Requests from clients negotiating protocol `2026-07-28` are stateless, and rmcp
  cancels those when their response connection drops (also not tested here).

