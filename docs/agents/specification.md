# Current specification and pending work

[Documentation index](../../README.md#documentation)

## Intent and implemented scope

Provide an efficient local MCP interface for LLMs to observe a dedicated browser,
act through OS input, and verify results. Structured observation is the primary
path; smooth trajectories and browser `isTrusted` are not proof of human origin.

Implemented: four mouse tools over stdio/loopback HTTP and two opt-in Windows
browser tools (`observe_browser`, `click_element`). The browser is launched
separately with a disposable profile. CDP observes; Enigo moves and clicks.
Calibration and element/document checks precede input, and a text postcondition
verifies a click. See [browser behavior](../browser.md) for the exact contract.

## Accepted constraints

- Keep the existing tools, transports, shared worker, cancellation, and emergency stop.
- Initial desktop scope is Windows with dedicated Chrome/Edge profiles. A second
  monitor may stay connected, but current input is restricted to the primary.
- Do not guess focus or coordinates. Distinguish dispatch, receipt, and result;
  do not automatically repeat uncertain actions.
- Use screenshots selectively when structured observations are insufficient.
- Preserve Windows privilege boundaries; window activation must report its actual
  outcome and must not imply that elevation restrictions can always be overcome.

## Pending deliveries

These are backlog items only. Tool names and detailed APIs remain to be designed.
The suggested next delivery combines priorities 1–3; priority 4 depends on a
consistent coordinate model, and priority 5 builds on reliable target selection.

### 1. Discover and select windows

- [ ] List eligible windows with title, application/process, bounds, monitor,
  minimized state, and foreground state.
- [ ] Return stable window references with lifetime validation; reject stale or
  ambiguous targets instead of choosing a similarly named replacement.
- [ ] Bind browser actions to the selected dedicated browser window.

Acceptance: the LLM identifies and selects the disposable Chrome window among
multiple applications and browser windows without user-prepared focus.

### 2. Activate windows and verify focus

- [ ] Attempt activation through supported Windows APIs and restore a minimized
  selected window where permitted.
- [ ] Confirm the exact foreground window before movement and pressure.
- [ ] Return a clear activation/privilege failure without clicking another app.

Acceptance: start with another application in the foreground, activate the test
browser, and confirm its identity. Also exercise denied activation and focus loss;
neither case may send a click to the wrong window.

### 3. Capture window and region screenshots

- [ ] Capture the selected window or a bounded region for visual ambiguity,
  canvas, and controls without useful accessibility labels.
- [ ] Include capture time, target identity, image dimensions, coordinate origin,
  monitor identity, and scale needed to map image points to desktop coordinates.
- [ ] Bound image size/cost and indicate unavailable, stale, or occluded capture
  conditions rather than treating an image as current proof of focus.

Acceptance: the LLM requests a screenshot for an ambiguous local control, locates
it, and confirms the action result. Ordinary labelled controls remain usable via
structured observations without mandatory screenshots.

### 4. Support two or more monitors

- [ ] Discover monitor bounds, work areas, primary identity, and per-monitor DPI.
- [ ] Support virtual-desktop coordinates, including negative origins and mixed
  scaling; distinguish image, CSS, and physical coordinates explicitly.
- [ ] Invalidate/recompute mappings after moving a window or changing display
  topology, scale, or resolution; define behavior for windows spanning monitors.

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

## Combined next-delivery acceptance

Start with another application focused. Discover the dedicated Chrome window,
activate and verify it, capture its window when needed, observe the target, click,
and confirm the fixture's expected change. Repeat over stdio and HTTP. Include
minimized/stale windows and denied focus as negative cases. Keep the current
primary-monitor constraint until priority 4 is implemented and validated.

## Remaining design questions and validation

Choose exact window-reference lifetimes, screenshot format/size limits, activation
timeouts, monitor-spanning behavior, and field-input semantics during the relevant
implementation. These proposals do not settle those API decisions.

Complete real desktop checks for Edge, focus/overlay behavior, hotkey activation,
page zoom, mixed display scales, and cancellation after pressure as applicable.
Existing scripted trials and their limits are documented in
[browser evaluation](../browser.md#measurement-and-evaluation) and
[development validation](../development.md#validation). Later retests that stop at
focus or primary-display refusal do not establish a successful real click.
