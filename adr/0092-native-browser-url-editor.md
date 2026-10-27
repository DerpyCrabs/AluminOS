# ADR0092: native browser URL editor

Status: native editing implemented; repeat-navigation TLS failure unresolved.
Active work redirected to ARM/KVM and performance by the user.

The native desktop owns an editable URL field in the existing title strip.
Ctrl+L selects it; physical keys use the same TextInput and Interaction service
as native editors. Ctrl+Space selects bounded PinyinTest, Space commits, and
system copy/paste retains owned text. Enter submits an HTTPS address through the
actual existing Ladybird navigation entry. Escape cancels composition, then
returns focus on a subsequent Escape. Mouse selection/focus and general origin
routing are not implemented by this slice.

BrowserOwner first deactivates the C++ frontend outside native masks/borrows,
then acquires the native session. It blurs native state before reactivating C++.
BUSY handoffs retain an owned action; no native mutable borrow or allocator mask
spans foreign calls. Native editor modifiers observe physical edges while DOM
owns focus too. The field uses the shared system font (including CJK fallback),
retained immutable title image and existing cursor/clip hierarchy. No fake DOM
text or network completion is generated.

The fresh field is initialized to the real startup URL, https://aluminos.test/browser.
This finite route remains constrained by authenticated native HTTP route policy;
a URL editor does not establish arbitrary-origin DNS/browser support. Validation
rejects empty/non-HTTPS/control/whitespace inputs; full URL parsing remains the
real engine's responsibility.

## Verification and ownership

Three Spark3 tests exercise genuine shared Interaction ownership, pinyin commit,
clipboard restoration, invalid-address rejection, owned navigation result and
actual font/title/cursor rasterization. A real x86 browser release link passes.
The changed browser seat has a focused Ctrl+L routing test.

The guest harness extends the existing scenario after its original final DOM
capture. It requires actual native 你好 presentation, preserves that screenshot,
restores the copied URL, types/deletes Latin x, and presses Enter. An actual post-presentation Latin-edit snapshot is required. A second
real request with successful status/body and an empty fresh-document screenshot
are required before acceptance. The server must record exactly two authenticated
nonce-bound /browser responses. Finite clock and certificate coverage checks remain mandatory; the expanded
Browser budget is specified below.

Unsafe accounting: browser_input increases 5 to 6 for one checked existing
navigation FFI call; browser_chrome and its tests are zero. BrowserOwner remains
14; desktop remains zero. No ARM changes or builds, local builds/tests, agents,
commits, or independent audit are claimed.

The first expanded guest timed out after all 108 physical ACKs and native
Chinese presentation; it is not accepted. Relevant corrections bind navigation
response identity after submission (rather than assuming request ID 2) and batch
native chrome publication at the existing bounded input-delivery boundary.
That correction kept the original bounds. The subsequently justified finite
scenario extension is recorded below; actual guest acceptance is pending.

## Expanded two-navigation budget

The initial 290-second guest/300-second clock budget belonged to the prior
single-page interaction scenario. Three retained expanded runs reached Enter
only near that deadline and remain failures. The complete two-navigation Browser
case now selects a fixed 440-second guest deadline and 450-second stamp-to-finish
clock budget. Network/Cxx retain 300 seconds. Browser certificate checks require
both actual leaf and CA coverage of [S,S+453], including the unchanged two-second
divergence and one-second rounding allowances. Stamp, prelaunch and final checks,
QMP continuity, exact HTTPS evidence and rendered-frame requirements remain.
This is a bounded scenario extension, not a claim that the earlier runs passed.

The extended run `run.jRE2aija` reached a real second-request TLS error 4 and C++
verification failure. Thus navigation remains blocked, not a deadline-only issue.
The user redirected priorities before further input iterations. Preserve these
results; ARM browser bring-up and performance/features now take precedence.
