# Contributing

[Documentation index](../README.md#documentation)

## Before Changing Code

Use the existing Rust architecture and locked dependencies. Read
[Architecture](architecture.md) and [Development](development.md) first. Update
the affected documentation in the same change when behavior, commands,
configuration, or decisions change.

## Reviewing Changes

Validate functional changes with the narrowest relevant checks, then run the full
[validation suite](development.md#validation-commands). Desktop trials must only
touch disposable scratch windows; never activate, cover, or close a personal
application. Separate automated (simulated), scripted desktop, and manual checks
when reporting evidence. Never automatically retry an uncertain action.

## Branches and Pull Requests

Create a dedicated branch before making changes on `main`. Explain the behavior
and validation in the pull request, open it with `gh`, and obtain user
authorization before opening or merging it. Do not bypass branch protection or
required checks. Explicit authorization already given for a task remains valid.
