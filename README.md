<h1 align="center">Kernel Mouse Move</h1>

A Rust MCP server for local mouse control over stdio or loopback Streamable HTTP.
It reads cursor position, moves along curved paths, clicks, and scrolls through OS
input APIs. Windows can discover and activate windows, capture window screenshots,
observe a dedicated Chrome/Edge tab through CDP, and click a referenced element
with a verified text change.

Smooth movement is not a guarantee of human origin or undetectable input.

## Quick Start

### Requirements

- Rust stable and the platform prerequisites in [Setup](docs/setup.md#build-and-connect).
- Windows 10+ with the MSVC toolchain and Microsoft C++ Build Tools for the primary
  supported target. macOS and Linux/X11 remain experimental; Wayland is excluded.
- Chrome or Edge with a disposable profile for the optional Windows browser tools.
- Windows 10 version 1903+ and supported graphics hardware for window capture.

### Installation

KMM has no published release or package; it can only be installed from source.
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

On Windows, mouse tools reach every monitor (coordinates are negative left of or
above the primary). `--desktop` additionally enables `list_monitors`, `list_windows`,
`activate_window`, `move_window_to_primary`, and `capture_window`. `--browser-cdp-port PORT` enables these tools plus
`observe_browser`, `click_element`, `select_tab`, `navigate`, `fill_field` and
`scroll_element`. Start a dedicated browser separately, then discover and activate
its window before observing and acting. Every browser action requires the explicit
`window_id`. Follow the [window and browser guide](docs/browser.md)
for screenshots, calibration, and verified clicks. Ctrl+Alt+F9 stops input in
desktop or browser mode until KMM is restarted.

Browser tabs, navigation, field entry and scrolling use the OS keyboard and wheel
and are described in the [browser guide](docs/browser.md#tabs-navigation-fields-and-scrolling).
Multi-monitor behavior was validated on one two-monitor layout; other layouts remain
untested. See the
[multi-monitor specification](docs/agents/multi-monitor.md).

## Development

See the [development guide](docs/development.md) for validation commands, evidence and
manual checks, and [Contributing](docs/contributing.md) for the review and pull request
workflow. Node 24+ is needed only for the browser evaluation runner.

## AI Coding Assistant

Follow [AGENTS.md](AGENTS.md). Read the [current specification](docs/agents/specification.md),
[architecture](docs/architecture.md), and [development guide](docs/development.md)
before changing behavior.

KMM is an MCP server, so an AI coding assistant tests it by acting as an MCP client:
build it, start it over stdio or HTTP, and call its tools itself (directly, or through
the [browser evaluation runner](docs/browser.md#measurement-and-evaluation)). Do not
hand desktop or MCP testing back to the user; report what was run, what failed, and
what could not be run. See [Testing as an MCP client](docs/development.md#testing-as-an-mcp-client).

## Documentation

- [Setup, MCP clients, HTTP security, and lifecycle](docs/setup.md)
- [Mouse tools, coordinates, and limitations](docs/usage.md)
- [Browser interaction and evaluation](docs/browser.md)
- [Architecture](docs/architecture.md)
- [Development, validation evidence, and manual checks](docs/development.md)
- [Contributing and review workflow](docs/contributing.md)
- [Specification index](docs/agents/specification.md), with
  [Windows desktop](docs/agents/windows-desktop.md),
  [multi-monitor](docs/agents/multi-monitor.md), and
  [browser actions](docs/agents/browser-actions.md) deliverables

## Project policies

Use trusted local MCP clients and disposable pages for desktop tests. Preserve
privilege boundaries, cancellation, and uncertain-action reporting. Follow
[Contributing](docs/contributing.md).

## LICENSE

Licensing is undecided; this repository does not currently include a license file.
