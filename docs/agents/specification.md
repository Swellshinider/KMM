# Current specification and pending work

[Documentation index](../../README.md#documentation)

## Intent and implemented scope

Provide an efficient local MCP interface for LLMs to observe a dedicated browser,
act through OS input, and verify results. Structured observation is the primary
path; smooth trajectories and browser `isTrusted` are not proof of human origin.

Implemented: four mouse tools over stdio/loopback HTTP, four opt-in Windows
desktop tools (`list_windows`, `activate_window`, `move_window_to_primary`, `capture_window`), and two opt-in
browser tools (`observe_browser`, `click_element`). `--desktop` enables the desktop
tools; `--browser-cdp-port` also enables browser tools. The browser is launched
separately with a disposable profile. CDP observes; Enigo moves and clicks.
Calibration and element/document checks precede input, and a text postcondition
verifies a click. See [browser behavior](../browser.md) for the exact contract.

## Accepted constraints

- Keep the existing tools, transports, shared worker, cancellation, and emergency stop.
- Initial desktop scope is Windows with dedicated Chrome/Edge profiles. Input,
  capture, and browser clicks work on any single monitor; windows spanning monitors
  are refused.
- Do not guess focus or coordinates. Distinguish dispatch, receipt, and result;
  do not automatically repeat uncertain actions.
- Use screenshots selectively when structured observations are insufficient.
- Preserve Windows privilege boundaries; window activation must report its actual
  outcome and must not imply that elevation restrictions can always be overcome.

## Window delivery and acceptance

The interfaces below implement priorities 1–3. The current release passed scripted
Chrome desktop evaluation over both transports; [validation evidence](../development.md#windows-desktop-delivery-2026-10-25)
separates those trials from simulated tests and remaining model-driven/manual checks.

### 1. Discover and select windows

- [x] List eligible windows with title, application/process, bounds, monitor,
  minimized state, and foreground state.
- [x] Return stable window references with lifetime validation; reject stale or
  ambiguous targets instead of choosing a similarly named replacement.
- [x] Bind browser actions to the selected dedicated browser window.

`list_windows` returns server-instance opaque IDs, native/process identity checks,
and destruction tracking. Every activation, capture, and browser click has an
explicit `window_id`; there is no implicit per-session selection. Browser clicks
remain restricted to one window in the connected dedicated profile.

Acceptance: the LLM identifies and selects the disposable Chrome window among
multiple applications and browser windows without user-prepared focus.

### 2. Activate windows and verify focus

- [x] Attempt activation through supported Windows APIs and restore a minimized
  selected window where permitted.
- [x] Confirm the exact foreground window before movement and pressure.
- [x] Return a clear activation/privilege failure without clicking another app.

`activate_window` has a two-second deadline, uses supported restore/foreground
APIs, and succeeds only after the exact target is foreground. It shares the input
worker and cancellation. Browser clicks never activate a target implicitly.

Acceptance: start with another application in the foreground, activate the test
browser, and confirm its identity. Also exercise denied activation and focus loss;
neither case may send a click to the wrong window.

### 3. Capture window and region screenshots

- [x] Capture the selected window or a bounded region for visual ambiguity,
  canvas, and controls without useful accessibility labels.
- [x] Include capture time, target identity, image dimensions, coordinate origin,
  monitor identity, and scale needed to map image points to desktop coordinates.
- [x] Bound image size/cost and report unavailable or stale capture conditions
  rather than treating an image as current proof of focus.

`capture_window` uses Windows Graphics Capture on Windows 10 version 1903+ to
capture covered windows without changing focus. Regions use physical pixels
relative to the captured window. Capture requires a window wholly on one monitor, rejects
minimized/changing targets, and runs separately from input. Defaults are PNG,
64 MiB source buffers, 1600-pixel longest output edge, 2 MiB encoded output, and a
two-second request deadline. Metadata defines image-to-desktop mapping. Protected
or omitted pixels cannot always be detected and are never claimed complete proof
of a control's current state. See the [exact contract](../browser.md#desktop-window-tools).

Acceptance: the LLM requests a screenshot for an ambiguous local control, locates
it, and confirms the action result. Ordinary labelled controls remain usable via
structured observations without mandatory screenshots.

## Pending deliveries

Additional browser actions remain backlog items. Their detailed APIs are not
settled by the current window delivery.

### 4. Support two or more monitors

- [x] Discover monitor bounds, work areas, primary identity, and per-monitor DPI
  (`list_monitors`).
- [x] Support virtual-desktop coordinates, including negative origins and mixed
  scaling; distinguish image, CSS, and physical coordinates explicitly.
- [x] Invalidate/recompute mappings after moving a window or changing display
  topology, scale, or resolution; windows spanning monitors are refused.

Implemented behavior: `move_mouse` accepts any on-monitor virtual-desktop point;
`get_mouse_position` adds the `desktop` rectangle; `list_windows` reports
`single_monitor`/`on_primary`; capture and `click_element` require a window wholly on
one monitor; browser calibration is keyed on the content geometry and its monitor
rectangle. Automated tests cover negative origins, gaps, and spanning windows with
simulated layouts. The acceptance below was run once on real hardware with a 125%
primary and a 100% portrait secondary on its left (see
[development validation](../development.md#multi-monitor-delivery-2026-10-30));
secondaries on other sides, three or more monitors, and runtime layout changes are
untested.

Acceptance: test a secondary monitor on each side of the primary, mixed DPI, a
cursor starting on the secondary, and a window moved between displays. Never reuse
an invalid calibration or silently offset a target.

### 5. Extend verified browser actions

- [ ] Select tabs and navigate with document/reference invalidation.
- [ ] Fill fields through an explicitly chosen input mechanism and verify values
  without exposing sensitive field content in routine observations.
- [ ] Scroll a selected element or page and observe its new state.
- [ ] Specify cancellation, side effects, expected outcomes, and uncertain-result
  reporting for each action before implementation.

Acceptance: complete a disposable local flow involving tab selection, navigation,
field entry, scrolling, and a final verified click without stale references or
automatic repetition of uncertain actions.

## Combined desktop-delivery acceptance

Start with another application focused. Discover the dedicated Chrome window,
activate and verify it, capture its window when needed, observe the target, click,
and confirm the fixture's expected change. Repeat over stdio and HTTP. Include
minimized/stale windows and denied focus as negative cases. Keep the current
the remaining multi-monitor layouts (other sides, three or more monitors, runtime changes) as manual work.

## Remaining design questions and validation

Field-input semantics remain to be designed when the corresponding backlog work
is implemented. Capture refuses windows that span monitors; IDs expire on window
destruction/identity change.

Complete real desktop checks for Edge, focus/overlay behavior, hotkey activation,
page zoom, mixed display scales, and cancellation after pressure as applicable.
Existing scripted trials and their limits are documented in
[browser evaluation](../browser.md#measurement-and-evaluation) and
[development validation](../development.md#validation). Later retests that stop at
focus or display refusal do not establish a successful real click.
