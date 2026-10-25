<h1 align="center">Kernel Mouse Move</h1>

A Rust MCP server for local mouse control over stdio or loopback Streamable HTTP.
It reads cursor position, moves along curved paths, clicks, and scrolls through OS
input APIs. Windows can also observe a dedicated Chrome/Edge tab through CDP and
click a referenced element with a verified text change.

Smooth movement is not a guarantee of human origin or undetectable input.

## Quick Start

### Requirements

- Rust stable and the platform prerequisites in [Setup](docs/setup.md#build-and-connect).
- Windows 10+ with the MSVC toolchain and Microsoft C++ Build Tools for the primary
  supported target. macOS and Linux/X11 remain experimental; Wayland is excluded.
- Chrome or Edge with a disposable profile for the optional Windows browser tools.
- Node 24+ only for the browser evaluation runner.

### Installation

Build from the repository root:

```sh
cargo build --release --locked
```

Register the executable with your MCP client for stdio, or start the local HTTP
server in PowerShell:

```powershell
.\target\release\kernel-mouse-move.exe --http
```

Use `http://127.0.0.1:3789/mcp` in Cindy. The endpoint has no authentication;
read the [connection and security guide](docs/setup.md#streamable-http-local).
CLI client registration and platform prerequisites are in [Setup](docs/setup.md).

### Uninstallation

Stop the KMM process and remove its entry from the MCP client where you registered
it. There is no installed service or startup task. Remove only build artifacts and
disposable browser profiles you no longer need; client removal does not remove
project documentation or user files.

## Usage

The default tools are `get_mouse_position`, `move_mouse`, `click_mouse`, and
`scroll_mouse`. Read position and display dimensions before sending input.
See [Mouse tools and limitations](docs/usage.md) for arguments and cancellation.

On Windows, `--browser-cdp-port PORT` additionally enables `observe_browser` and
`click_element`. Start a dedicated browser separately; follow the
[browser interaction guide](docs/browser.md) for calibration and verified clicks.
Ctrl+Alt+F9 stops input in browser mode until KMM is restarted.

Window selection/activation, screenshots, multiple-monitor control, and additional
browser actions are **pending**, not available tools. See the
[specification and priorities](docs/agents/specification.md#pending-deliveries).

## AI Coding Assistant

Read the [current specification](docs/agents/specification.md),
[architecture](docs/architecture.md), and [development guide](docs/development.md)
before changing behavior. This repository does not currently contain a committed
`AGENTS.md`; follow the instructions supplied by the user and development host.

## Documentation

- [Setup, MCP clients, HTTP security, and lifecycle](docs/setup.md)
- [Mouse tools, coordinates, and limitations](docs/usage.md)
- [Browser interaction and evaluation](docs/browser.md)
- [Architecture](docs/architecture.md)
- [Development, validation evidence, and contribution workflow](docs/development.md)
- [Current specification, pending deliveries, and acceptance criteria](docs/agents/specification.md)

## Project policies

Use trusted local MCP clients and disposable pages for desktop tests. Preserve
privilege boundaries, cancellation, and uncertain-action reporting. Follow the
[review workflow](docs/development.md#reviewing-changes).

## LICENSE

Licensing is undecided; this repository does not currently include a license file.
