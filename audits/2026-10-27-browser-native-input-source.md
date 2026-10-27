# x86 native browser input source review — 2026-10-27

Disposition: one consequential blocker remains in input-result handling. The reviewed ownership, allocator-mask and linked stack delta is acceptable within the limits below; this is not unconditional input integration approval. No guest input or whole-goal acceptance is established.

Scope: ADR0081 actual x86 native integration, the ADR0079/0080 Interaction bridge and combined C++ derivative. Read-only local/Spark2 inspection only; no builds, tests, VM execution, agents or commits were performed. This audit is the only file written by this review.

## Consequential blocker

**P1 — ordinary rejected input terminates the entire browser.** `kernel/src/browser_input.rs:140` recognizes only success and BUSY; every other final status becomes an error. `kernel/src/browser_owner.rs:174–177` sends that error to the terminal owner fatal hook.

These are reachable ordinary outcomes, not malformed ABI or broken ownership:

- On a fresh editable textarea, Ctrl+V before any copy reaches `Interaction::command(Paste)` in `services/interaction/src/lib.rs`, returning ClipboardUnset (4). The C++ clipboard/apply path preserves that status. Native dispatch then terminates the browser.
- Ctrl+Z with no matching history reaches `InteractionState::history` in `personality/libc/browser/NativeView.cpp:273–279`, returning EDIT_REJECTED (13). Native dispatch also terminates the browser.
- A page legitimately cancelling `beforeinput`, or synchronously changing focus/selection/value during that event, causes the C++ revision/anchor checks to reject the edit. `edit_document` returns 13 rather than performing the stale mutation; the new integration converts that correct rejection into a browser fatal.

Required correction: distinguish a completed, rejected user operation from transport/contract failure. Consume ordinary clipboard-unset and edit-rejected commands without retrying or sending them through legacy input, then synchronize the frontend/overlay and permit subsequent input. Preserve terminal handling for genuine invariant violations and preserve BUSY retry semantics. A rejected operation must not be reported as a successful document mutation. In particular, do not indiscriminately treat every nonzero status as success or fall back on rejection: a C++ operation can have cancelled composition or applied an earlier edit before rejecting a later action.

The four saved pure routing checks do not cover this branch: their `cfg(test)` inclusion excludes the native dispatch module. This finding follows the actual source call chain, not a new execution. The focused follow-up verification should exercise fresh-clipboard paste, empty-history undo, and a cancelled `beforeinput`, followed by a successful ordinary edit, while confirming no duplicate insertion or browser termination.

## Ownership, reentry, mutation and routing

`main` transfers the genuine retained NativeInput pair out of the admitted namespace into the browser path. The browser feature includes input and suppresses the standalone input smoke; the build exception for simultaneous input/network remains x86 Browser-specific. `BrowserOwner::new` checks actual context/thread identity and the two required device capabilities. The initial task owns the devices permanently.

The owner creates one persistent system Interaction, installs the existing six ADR0080 exports once before C++ startup, and supplies real owner/context checks and the Host mask. It does not create another C++ clipboard or IME. Bridge session mutation is serialized by its Enter guard; native Interaction borrows, descriptor allocation and batch destruction occur under the real mask. Returned batch strings remain owned until their single release. Foreign selection release occurs after the native mask/borrow ends, with the bridge reentry guard still held. No new borrow/mask-crossing foreign callback was found.

`service_input` copies device reports, routes desktop input and stores scalar commands while masked. Report buffers are destroyed before that mask ends. The copied front command outlives neither a borrowed queue element nor a native mutable borrow. Dispatch and snapshot calls occur outside the NativeSeat/State borrows and masks; successful commands are popped under a fresh mask. BUSY keeps the front command and blocks further device polling. The inspected C++ BUSY gates precede the relevant operation. Whole synchronous Interaction edit batches are applied before returning; consumed text is not also sent to legacy text insertion.

The legacy path uses scalar=0, pinned key codes and translated modifier bits. The two sides of Shift/Control/Alt/Meta are tracked independently. Absolute axes are delivered together before a button transition; body coordinates subtract the actual window origin and 36-pixel title. Body presses retain their outside release, while title presses are not injected as application presses. Desktop focus transitions are queued before the associated pointer command. C++ synchronization waits for its queued input to drain before acting on the current editor; focus/selection revision checks protect against synchronous page mutation. Native Rust code does not edit the DOM.

The routing guarantee is FIFO for the commands produced from copied reports, not global hardware chronology: the two devices are drained in array order and carry no shared timestamp ordering. A burst spanning both devices can therefore be ordered by polling rather than physical arrival. The saved checks do not prove cross-device focus/modifier timing. This is an explicit acceptance limit, not evidence of a second demonstrated ownership defect.

Snapshot layout assertions match the frontend ABI: 104 bytes, session at 32, caret at 48 and owned preedit at 72. The genuine frontend allocation stays alive while Rust reads/copies its bytes. The release callback executes once after native work and its mask have ended, including normally returned snapshot rejection paths. Missing focus/composition/geometry clears the overlay. Native Font rasterization is clipped to the 960×668 body and screen bounds; it does not modify the retained browser image or DOM. Lazy font parsing and presentation remain real allocation/latency obligations for guest verification.

## Finite limits and linked stacks

- Exactly two retained input devices; each poll is capped at 256 transport events. New polling waits for the pending queue to empty. Routing checks a 1024-command ceiling after each batch and terminates on overflow or resynchronization; it is not a preallocated queue or loss-recovery guarantee.
- At most one native command is dispatched per outer pump. The C++ legacy queue has a 256-event admission bound. BUSY has no retry-count or elapsed-time ceiling, so liveness under a permanently busy frontend is not established by these limits.
- Snapshot text admission is 4096 bytes. The current system preedit itself is one acute accent (two UTF-8 bytes), with at most two system actions per key; C++ validates batches at eight descriptors and retains at most 64 undo and 64 redo transactions. These are count bounds, not a bound on arbitrary document/clipboard string allocation.
- Font size is clamped to 8–48; its raster width is 960 and existing Font height bound is 128. The actual body remains 960×668, desktop output 1024×768. Missing geometry is not replaced with an invented caret.
- Prior accepted owned-memory limits remain: 256-write bounded publication, 248-page chunks, 7168 pages per owned allocation and 512 manifest entries. This review does not enlarge those limits or infer runtime capacity sufficiency.

Inspected the supplied `integration.disasm`. Reservations exclude saved registers and return addresses:

| Function | Reservation |
| --- | ---: |
| `kernel_main` | `0x634b8` (406712 bytes) |
| `browser_guest::run` | `0x1bb8` (7096 bytes) |
| `browser_guest::enter` | `0x1cf8` (7416 bytes) |
| `browser_guest::setup` | `0xa92e8` (692968 bytes) |
| Host `map_owned` | `0x128` |
| `extend_mapping_inner::<256>` | `0x13f98` |
| `preflight_extension::<256>` | `0x15b78` |
| `publish_extension::<256>` | `0x1ba48` |
| `change_owned` | `0x35548` |

The normal initial-stack mapping chain, using the prior reviewed publication/inspection accounting, now reserves approximately 626128 bytes before saved registers and small helpers, leaving 422448 bytes in the 1 MiB boot-stack request. Preflight and publication are sequential, not additive live frames. `enter` plus `setup` reserve 700384 bytes on the separate guarded 4 MiB initial browser task; setup returns before the permanent pump/input loop. Do not add setup to main's stack or to every later input operation. The earlier 768 KiB remaining-stack admission for browser VM operations remains relevant. No new stack-size blocker was found; this is static accounting of these normal paths, not a measured high-water mark or universal foreign-code bound.

## Evidence and identity

Read existing Spark2 `/tmp/aluminos-browser-interaction-live-01` logs: four checks pass in `input-tests.log`; `input-modifier-red.log` fails the independent-side modifier assertion after the deliberate mutation; `input-final-green.log` restores four passes. `integration-check.log` and `integration-link.log` finish optimized release successfully. `integration-layout.log` records aligned image sections/full LOAD coverage for the shared fresh-cargo output path. These are retained results, not reruns and not runtime input evidence.

Independently hashed retained `interaction-kernel.elf`:

`c3c2d6eb215095477631c78fb8ef2cddcaa43df48d52b986671b9eb1600412d1`.

All five reviewed kernel Rust sources, the Interaction crate, pure routing test, `kernel/build.rs`, kernel/workspace manifests and workspace lock matched their Spark2 live-01 copies by independently compared SHA-256. In particular, reviewed `browser_input.rs` is `c0d3cc8990f398cf2fc94928c856b0261fcee4aa1aea0d947eb55901798af00a` and `browser_owner.rs` is `36af438d54eb29b49b5fa99ec038835906a8b14ed0a29a21a84fd60c9ce668d9`.

Inspected `combine-render.py` and `/tmp/aluminos-browser-interaction-render-01/provenance.json`. The recipe authenticates the prior Interaction LibWeb and entry archives, rebuilds both NativeView and its allocating Engine against the overlay header, and compares archive membership so only those two WebView objects change. The current NativeView source/header/Interaction header hashes match recorded provenance. Independent hashing of all 78 input-manifest rows found no mismatch (76 archives plus allocator bridge and resources).

Independently hashed selected archives:

| Archive | SHA-256 |
| --- | --- |
| `liblagom-webview.a` | `b8aadb1d58dc0cb60fe23cd203c8c1ac635e0220dee1c2fb040b8a059b95461a` |
| `liblagom-web.a` | `35293f5fc4242ed2e38b81c0a08eb06253fa42ca05901c86f7bd41b9d81c6dcb` |
| `libaluminos-browser-entry.a` | `6b5c923d1c104bc5751403a3a15d593dab954bdfadd845e0622647f3c3b9c02b` |

This is the combined Interaction/Visible/timer derivative, not an assumption that the old visibility-only archive includes Interaction. Final frozen evidence registration remains parent-owned.

## Exact unsafe ceilings and acceptance boundary

Independently counted textual `unsafe` occurrences after applying only `scripts/arch-check.py::code_only`; the policy scanner itself was not run. These are justified finite ceilings for the inspected source, not a waiver of the blocker:

| Source | Count / ceiling |
| --- | ---: |
| `kernel/src/browser_input.rs` | 5 |
| `kernel/src/browser_owner.rs` | 11 (previous 10) |
| `kernel/src/browser_services.rs` | 10 |
| `kernel/src/browser_guest.rs` | 39 |
| `kernel/src/main.rs` | 33 |
| `personality/browser-interaction/src/lib.rs` | 21 |
| `tests/browser-input/src/lib.rs` | 0 |

The owner increment is the real unsafe NativeServices implementation; the input file's five occurrences cover the foreign declarations/calls, snapshot slice and release. Exact policy registration remains pending in the inspected budget (owner still 10); registration cannot establish input correctness.

`tests/browser-build/evidence/burst-guest` remains an actual rendered HTTPS-page diagnostic failure: its retained result reports timeout, unavailable browser verifier, no checked input baseline/final state and zero acknowledged input commands. Its older ELF is not the input-integration ELF above. The ADR0081 opening statement about rendering must be read with that boundary, not as prior guest acceptance. Native café/preedit, clipboard, focus/navigation, final scanout and continued operation after ordinary rejected input remain unaccepted. No new guest was run by this review.
