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

Work on a dedicated branch, not on `main`. Explain the behavior and validation in
the pull request. A pull request merges after its required checks pass.
