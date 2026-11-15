# Specification

[Documentation index](../../README.md#documentation)

## Intent

Provide an efficient local MCP interface for LLMs to observe a dedicated browser,
act through OS input, and verify results. Structured observation is the primary
path; smooth trajectories and browser `isTrusted` are not proof of human origin.

## Implemented scope

- Four mouse tools over stdio and loopback HTTP: `get_mouse_position`, `move_mouse`,
  `click_mouse`, `scroll_mouse`.
- Opt-in Windows desktop tools (`--desktop`): `list_monitors`, `list_windows`,
  `activate_window`, `move_window_to_primary`, `capture_window`.
- Opt-in browser tools (`--browser-cdp-port`, includes the desktop tools):
  `observe_browser`, `click_element`, `select_tab`, `navigate`, `fill_field`,
  `scroll_element`.

The browser is launched separately with a disposable profile. CDP observes; Enigo moves,
clicks, types and scrolls. Calibration and element/document checks precede input, and a
postcondition verifies each action. See [browser behavior](../browser.md) for the exact contract.

## Deliverables

| Deliverable | Status | Document |
| --- | --- | --- |
| Window discovery, activation, capture | Implemented | [windows-desktop.md](windows-desktop.md) |
| Two or more monitors | Implemented; one real layout validated | [multi-monitor.md](multi-monitor.md) |
| Tabs, navigation, field entry, scrolling | Implemented | [browser-actions.md](browser-actions.md) |

## Accepted constraints

- Keep the existing tools, transports, shared worker, cancellation, and emergency stop.
- Desktop scope is Windows with dedicated Chrome/Edge profiles. Input, capture, and
  browser actions work on any single monitor; windows spanning monitors are refused.
- Do not guess focus or coordinates. Distinguish dispatch, receipt, and result;
  do not automatically repeat uncertain actions.
- Use screenshots selectively when structured observations are insufficient.
- Preserve Windows privilege boundaries; window activation must report its actual
  outcome and must not imply that elevation restrictions can always be overcome.

## Open questions

Real desktop checks still pending: Edge, focus/overlay behavior, hotkey activation,
page zoom, mixed display scales, and cancellation after pressure. Each feature
document lists its own remaining manual work; the combined list is in
[what is not verified](../development.md#not-verified). Additional browser actions remain backlog items; their APIs are not settled.
