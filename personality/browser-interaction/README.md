# Browser system Interaction bridge

`no_std + alloc`, six exact synchronous C exports through
`export_browser_interaction!(SLOT, Backend, fatal_path)`. The backend implements
unsafe `NativeServices` and borrows the one persistent system Interaction through
`with_interaction`; it supplies actual owner checks, Host allocation-mask RAII,
and terminal failure handling. Create `static Runtime<Backend>` with
`Runtime::new(&BACKEND)` and `SLOT.install(&RUNTIME)` before entry.

Full API, ownership contract, unsafe inventory and parent obligations:
[ADR0080](../../adr/0080-browser-interaction-bridge.md).
Focused evidence: [tests](../../tests/browser-interaction/README.md).

## System engine shortcut

Ctrl+Space selects Latin/PinyinTest through the existing key export. Both chord
edges and repeated downs are consumed using an idempotent Cancel batch, so the
current C++ frontend does not forward an empty Control batch as a page shortcut.
The actual current service session is checked before changing latch/mode state.
A successful focus acquisition resets the Space latch; the selected system mode
persists. Releasing Space updates the latch even if Control was released first.
The C ABI and ownership/masking rules are unchanged. See ADR0091 for the bounded
engine and the distinction between owned Chinese commit edits and browser-font
runtime acceptance.
