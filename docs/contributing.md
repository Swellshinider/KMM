# Contributing

[Documentation index](../README.md#documentation)

## Before changing code

Use the existing Rust architecture and locked dependencies. Read the
[architecture](architecture.md) and [development guide](development.md) first. Update
the affected documentation in the same change when behavior, commands, configuration
or decisions change.

## Reviewing changes

Validate functional changes with the narrowest relevant checks, then the wider
[validation](development.md#validation) when needed. Browser desktop trials are opt-in
and must use a disposable local page. Separate simulated input tests, scripted desktop
trials, and model-driven checks when reporting evidence. An unconfirmed action must not
be retried automatically.

For window, screenshot and browser-action changes, run the
[browser evaluation](browser.md#measurement-and-evaluation) against the current build
over both transports. Inspect the saved native window and covered-region PNGs and their
coordinate metadata. The runner owns its scratch window and disposable browser profile;
it must not activate, cover, or close a personal application. Forced activation denial,
protected capture, focus loss during pressure, and the physical emergency hotkey still
require controlled manual checks (see [what is not verified](development.md#not-verified)).
Earlier trial counts do not establish tools or parameters added after them.

## Branches and pull requests

Create a dedicated branch before changes on `main`. Explain the behavior and validation
in the pull request, open it with `gh`, and obtain user authorization before opening or
merging it. Do not bypass branch protection or required checks. Explicit authorization
already given for a task remains valid.
