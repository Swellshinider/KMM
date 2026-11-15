# Verified browser actions

[Specification index](specification.md) · [Documentation index](../../README.md#documentation)

Status: implemented. Beyond `observe_browser` and `click_element`, KMM provides
`select_tab`, `navigate`, `fill_field` and `scroll_element`.

- [x] Select tabs and navigate with document/reference invalidation.
- [x] Fill fields through an explicitly chosen input mechanism and verify values
  without exposing sensitive field content in routine observations.
- [x] Scroll a selected element or page and observe its new state.
- [x] Specify cancellation, side effects, expected outcomes, and uncertain-result
  reporting for each action.

Mechanism: all input is OS input (Enigo). Tabs and navigation use browser keyboard
shortcuts, not CDP commands. Every action takes an explicit `window_id` and `tab_id`,
holds the input lease for at most 10 s, and is stopped by cancellation, session
deletion, or Ctrl+Alt+F9. Every key is sent only while the bound browser window is
foreground and unchanged. Nothing is retried. A result separates `command`
(`not_sent`/`sent`/`unknown`) from `result` (`confirmed`/`unconfirmed`); input that may
have been delivered before a failure is `unknown`, never `not_sent`.

| Tool | Side effects | Confirmed when | Uncertain when |
| --- | --- | --- | --- |
| `select_tab` | Ctrl+PageDown, up to one cycle | the requested tab is the focused tab | the tab never became current; tabs that were passed stay switched |
| `navigate` | Ctrl+L, typed `http(s)` URL, Delete, Enter | the tab has a new document at the requested scheme, host and path | Enter may have been sent but the page did not change; the address bar may hold the typed URL |
| `fill_field` | one click, Ctrl+A, typed text | the field is focused and its value equals the text | focus was not confirmed (nothing typed), or typing was interrupted (field content unknown) |
| `scroll_element` | one pointer move, wheel steps | a trusted wheel event arrived and the scroll offset changed | the wheel was sent but the offset did not change |

- `navigate` accepts only `http://` and `https://` URLs without whitespace or control
  characters. All earlier element references expire with the old document.
- `fill_field` accepts text-like `input` and `textarea` fields only. The text never
  appears in results, errors, or observations; the result reports `value_matches` and
  the value length. Password fields are allowed under the same rule.
- `scroll_element` scrolls the nearest scrollable ancestor of a referenced element, or
  the page when no element is given, and reports offsets before and after. Elements
  move, so observe again afterwards; references stay valid.

See the [browser guide](../browser.md#tabs-navigation-fields-and-scrolling) for the
exact contract. Automated tests cover the key sequences, modifier release,
cancellation between characters, URL validation, tool schemas and result states with
fake input. The disposable-page trials (including the combined flow) are in
`tests/browser_eval.mjs` and passed on a real desktop over stdio and HTTP with Chrome
on one monitor (see [development validation](../development.md#scripted-desktop-trials)).

Acceptance: complete a disposable local flow involving tab selection, navigation,
field entry, scrolling, and a final verified click without stale references or
automatic repetition of uncertain actions.

Remaining manual work: address-bar autocomplete and locale behavior, IME text entry,
cancellation and focus loss during real typing, three or more tabs, and long text (see
[what is not verified](../development.md#not-verified)).
