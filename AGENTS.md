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

- KMM is an MCP server. Verify changes by acting as an MCP client yourself, as described in
  [Testing as an MCP client](docs/development.md#testing-as-an-mcp-client); do not hand desktop
  or MCP testing back to the user.
- Run desktop trials only against disposable pages and windows. Never activate, cover, or close
  a personal application.
- Never retry an uncertain action automatically; keep dispatch, receipt, and confirmed result
  distinct. Preserve cancellation and the Ctrl+Alt+F9 emergency stop.
- Report evidence separately as simulated, scripted desktop, or model-driven.

## Project context

- [Specification index](docs/agents/specification.md): intent, accepted constraints, and deliverables.
- [Architecture](docs/architecture.md)
- [Development and validation](docs/development.md)
- [Contributing](docs/contributing.md)

## Git workflow

Branch, commit, pull request, and approval rules are in [Contributing](docs/contributing.md#branches-and-pull-requests).
