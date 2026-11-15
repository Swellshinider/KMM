# Multi-monitor support

[Specification index](specification.md) · [Documentation index](../../README.md#documentation)

Status: implemented and validated on one real two-monitor layout; other layouts are
untested.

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
[development validation](../development.md#real-multi-monitor-hardware)).

Acceptance: test a secondary monitor on each side of the primary, mixed DPI, a
cursor starting on the secondary, and a window moved between displays. Never reuse
an invalid calibration or silently offset a target.

Remaining manual work: secondaries on the right of, above or below the primary, three
or more monitors, and runtime layout or scale changes.
