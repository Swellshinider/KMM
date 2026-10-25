# Architecture

[Documentation index](../README.md#documentation)

KMM is one Rust binary. The default transport is MCP stdio; the optional HTTP
transport binds IPv4 loopback. Browser tools are opt-in and Windows-only.

| Module | Responsibility |
| --- | --- |
| `src/main.rs`, `src/cli.rs` | Parse options, start the runtime, connect transports, and coordinate shutdown. |
| `src/server.rs` | MCP tool schemas and handlers for the shared input worker and optional browser service. |
| `src/http.rs` | Streamable HTTP, Host/Origin checks, sessions, and session cancellation. |
| `src/input.rs` | Serialized Enigo input, one-waiter queue, transactions, cancellation, and defensive release. |
| `src/motion.rs` | Bounded curved trajectories and movement timing. |
| `src/browser.rs`, `src/browser_page.js` | Loopback CDP discovery, compact accessibility/DOM observations, document-bound references, and page checks. |
| `src/browser_action.rs` | Coordinate calibration, guarded element clicks, postcondition verification, and action metrics. |
| `src/native.rs` | Windows content-window geometry, focus/display checks, and emergency hotkey. |

Browser observation uses CDP; mouse movement and clicks use Enigo. All old and new
input operations share the same worker. A successful OS dispatch, browser receipt,
and confirmed page result are distinct states. There is no automatic replay after
an uncertain action.

The current browser path requires a dedicated window already in the foreground,
with its complete content area and the cursor on the primary display. Window
discovery/activation, image capture, and multiple-monitor control are planned in
the [specification](agents/specification.md), not implemented modules.

See [HTTP lifecycle](setup.md#lifecycle-differences-from-stdio),
[coordinate checks](browser.md#coordinates-and-checks), and
[validation](development.md#validation) for operational details.
