# Architecture

[Documentation index](../README.md#documentation)

KMM is one Rust binary. The default transport is MCP stdio; the optional HTTP
transport binds IPv4 loopback. Desktop and browser tools are opt-in and Windows-only.

| Module | Responsibility |
| --- | --- |
| `src/main.rs`, `src/cli.rs` | Parse options, start the runtime, connect transports, and coordinate shutdown. |
| `src/server.rs` | MCP tool schemas and handlers for the shared input worker and optional desktop/browser services. |
| `src/http.rs` | Streamable HTTP, Host/Origin checks, sessions, and session cancellation. |
| `src/input.rs` | Serialized Enigo input, one-waiter queue, transactions, cancellation, and defensive release. |
| `src/motion.rs` | Bounded curved trajectories and movement timing. |
| `src/browser.rs`, `src/browser_page.js` | Loopback CDP discovery, compact accessibility/DOM observations, document-bound references, and page checks. |
| `src/browser_action.rs` | Coordinate calibration, guarded element clicks, postcondition verification, and action metrics. |
| `src/native.rs` | Windows content-window geometry, focus/display checks, and emergency hotkey. |
| `src/desktop.rs` | Window enumeration, lifetime-bound references, destruction tracking, metadata, and verified activation. |
| `src/capture.rs` | Covered-window capture, bounded crop/resize/PNG output, and image-to-desktop mapping metadata. |

Browser observation uses CDP; mouse movement and clicks use Enigo. All old and new
input operations share the same worker. A successful OS dispatch, browser receipt,
and confirmed page result are distinct states. There is no automatic replay after
an uncertain action.

Desktop mode tracks window identity on a dedicated message-loop thread. Activation
uses the existing input worker and its cancellation rules. Capture uses a separate
worker so waiting for graphics frames cannot block mouse cancellation. Both MCP
transports share these services; no selected-window state is stored per session.

The browser path requires one window in its dedicated profile, with its complete
content area and the cursor on the primary display. Clients discover and activate
that window explicitly; browser clicks validate the requested window against the
connected CDP process. Screenshots are optional snapshots, never proof of current
focus. Multiple-monitor control remains [pending](agents/specification.md#pending-deliveries).

See [HTTP lifecycle](setup.md#lifecycle-differences-from-stdio),
[coordinate checks](browser.md#coordinates-and-checks), and
[validation](development.md#validation) for operational details.
