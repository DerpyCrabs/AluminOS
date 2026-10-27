# ADR0040: Reusable native text frontend controller

Status: implemented and focused host-tested; parent guest/runtime integration pending.

## Decision

Add `ui/text` (`aluminos-text`) alongside the existing `ui/desktop`. Retain its
ordinary synchronous native event boundary and the direct owned-action contract
from `services/interaction`. One caller-owned system `Interaction` remains shared
across editors; a seat `TextInput` translates native keys/modifiers and an `Editor`
owns each document, caret, selection and transient composition display. There is
no duplicate IME algorithm or clipboard, per-app service, protocol, POSIX layer,
unsafe code, architecture conditional, font or renderer.

The frozen public API and parent call sequence are documented in
[`ui/text/README.md`](../ui/text/README.md). `TextInput::focus` changes the service
session and clears the old frontend. `handle` accepts native `input::Event` and
applies service actions directly in order. `Editor::select` validates scalar byte
boundaries and cancels before moving. Display borrows expose text, directional
anchor/caret, ordered selection and preedit with its replacement range. Focus
sessions are checked before document mutation. Out-of-band service focus changes
are detected at the next editor operation, so owners must use the focus helper
for immediate old-display cleanup.

Ctrl+A, selection navigation and Delete are editor policy. Ctrl+C/X/V,
Backspace, acute composition and clipboard storage use existing Interaction
operations. Copy/cut snapshot actual selected document bytes; no-selection
copy/cut preserve the clipboard. Seat modifiers survive focus changes. Input loss
resets modifier/lock assumptions and cancels composition. Enter/Tab commit through
the service before parent submission/traversal. Every operation is synchronous;
there is no deferred edit transport or implicit frontend callback.

## Explicit scope

Unicode scalar boundaries guarantee valid UTF-8 but do not implement grapheme
editing. Home/End mean document boundaries; visual lines, bidi, word movement,
undo, rich text and read-only editing are out of scope. Keyboard composition and
layout remain the service's existing US Latin subset. Native C++/Ladybird glue,
workspace registration, actual guest focus policy, scene text rendering, kernel
input routing and runtime acceptance are parent-owned. Rust owned types are not
an FFI layout contract. Successful host tests do not attest Ladybird or OS typing.

## Evidence (2026-10-26)

All builds and execution used Spark3 SSH alias `spark-3`, isolated directory
`/home/crab/Projects/AluminOS-runs/text.Onp2264J`, nightly-2026-10-26, maximum eight
jobs. The isolated workspace includes only ui/text, drivers/input and
services/interaction; no parent workspace file was edited by this work.

- `red.log`: tests uploaded before implementation fail on missing Editor,
  TextInput and Error APIs in the empty library.
- `green.log`: the initial four tests pass after implementation.
- `final.log`: all five focused integration tests pass after adding seat/focus
  lifecycle coverage and formatting. Tests exercise real native Event sequences
  through the controller and real Interaction: acute preedit/commit, two editors
  copying/cutting/pasting through one clipboard, focus cancellation and stale
  rejection, cancellation before movement, invalid-byte rejection, multibyte
  deletion and selection replacement, both Shift keys, repeat/Caps Lock, input
  loss, forward Delete, Tab commit, and unset paste preserving composition.
- `x86.log`: `cargo +nightly-2026-10-26 build -j 8 -p aluminos-text --lib
  --target x86_64-unknown-none` passes.

Host test command: `cargo +nightly-2026-10-26 test -j 8 -p aluminos-text`.
Host execution uses the Spark's native host target; the sole freestanding target
build is x86. No local compilation/tests, ARM guest/target build, QEMU, delegated
agents or commits were used. Only new ui/text files and this ADR are delivered.
