# Agent instructions

Read the [README](README.md) and the relevant project documentation before changing files.

## Working rules

- Follow existing architecture and conventions; make the smallest complete change.
- Inspect the affected code, callers, and validation commands before editing.
- Preserve unrelated work and never expose credentials or private configuration.
- Ask about consequential missing decisions; state safe, reversible assumptions.
- When a change alters behavior, commands, configuration, or decisions, update the affected documentation in the same change.
- Validate changed behavior with the narrowest relevant checks. State what was actually run and what remains unverified.

KMM-specific rules:

- KMM is a standalone CLI (`kmm`). Verify changes by running the built `kmm` binary directly
  (automated tests + scripted desktop trials when desktop behavior changed); do not hand
  verification back to the user.
- Run desktop trials only against disposable windows. Never activate, cover, or close
  a personal application.
- Never retry an uncertain action automatically; keep fail-fast reporting clear.
  Preserve `Ctrl+C` cancellation, the `Ctrl+Alt+F9` emergency stop, and defensive button/key release.
- Report evidence separately as automated (simulated), scripted desktop, or manual.

## Project context

- [Specification index](docs/agents/specification.md): intent, scope, and accepted constraints.
- [Architecture](docs/architecture.md)
- [Usage and JSON schema](docs/usage.md)
- [Development and validation](docs/development.md)
- [Contributing](docs/contributing.md)

## Git workflow

Branch and pull request rules are in [Contributing](docs/contributing.md#branches-and-pull-requests).
Open pull requests with `gh`, and obtain user authorization before opening or
merging one; authorization already given for a task remains valid. Do not bypass
branch protection or required checks.
