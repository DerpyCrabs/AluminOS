# Native browser seat integration

Current evidence: [ADR0086 viewport resize](../browser-resize/README.md) records
seven passing routing tests and a complete x86 guest with 46 physical inputs,
real IME/clipboard and browser resize/restoration. The production command now
runs these routing tests with output under root `target/browser-input`.
The records below are historical failures and intermediate proofs, preserved
without upgrading their original verdicts.

Spark2 only, maximum eight jobs. Run the pure production routing tests with
`cargo +nightly-2026-10-26 test --manifest-path tests/browser-input/Cargo.toml`.
Four tests pass; the independent-modifier regression deliberately replaces one
release's bit clear with clearing all held modifiers, reaches a failing assertion,
then passes after restoration. No local tests or ARM work.

Retained production snapshot: `/tmp/aluminos-browser-interaction-live-01`.
Real x86 release link/layout and six Interaction symbols verified; immutable ELF
`interaction-kernel.elf` SHA256
`c3c2d6eb215095477631c78fb8ef2cddcaa43df48d52b986671b9eb1600412d1`.
Combined C++ inputs: `/tmp/aluminos-browser-interaction-render-01/inputs`.
Only NativeView and Engine were rebuilt on top of the authentic prior Interaction
LibWeb/entry; all other archive members and resource pins are preserved.

Actual build command, from retained source, uses CARGO_BUILD_JOBS=8,
CARGO_TARGET_DIR=/tmp/aluminos-browser-callbacks.pJkFOnEr/fresh-cargo and
ALUMINOS_BROWSER_INPUTS=/tmp/aluminos-browser-interaction-render-01/inputs:
`cargo +nightly-2026-10-26 build --locked -p aluminos-kernel --release
--target x86_64-unknown-none --features test-browser -Zbuild-std=core,alloc
-Zbuild-std-features=`. Check the immutable copy above, since the build cache may
be reused later. Exact hashes, logs and C++ provenance are adjacent.

Two initial integration failures were preparation/gating failures: copied
Cargo.lock was read-only, then the old network-image gate rejected Browser's new
input dependency. Source gate now permits only Browser's combination; ordinary
network and thread smoke exclusions remain. The new Runtime crate is the only
lockfile addition. Full frontend editing, preedit and clipboard execution remain
unverified until the real guest. See ADR0081.

The reviewed ordinary-rejection correction is separately hashed in
`evidence/rejection-source.sha256`; rejection red/green and link/layout logs are
retained. It consumes stale/unset/rejected operations without fallback and leaves
BUSY queued. Corrected ELF a1c9dea4035ed2a20e0753a716c48d63112e1e1e8ef7bc6f3d225f5ac46c5a3d.

The first input diagnostic uses `prepare-diagnostic.py` on a disposable copy of
the retained reused-ELF browser harness. It sends 38 acknowledged physical QMP
commands with actual baseline/preedit/final PPM barriers. The HTTPS page cancels
a real beforeinput for x, then requires both actual DOM values to equal café for
the final green status. No runtime script injection or fake edit is used. The
browser acceptance gate remains unavailable, so the command cannot become a
whole-goal success. The old empty-page image passes baseline and fails both later
barriers. Root source remains untouched by this diagnostic harness.

First guest result: **failure/timeout**, retained in `evidence/guest-01/`.
Spark2 invocation `run-1793062371686682030-1771584`, guest
`x86_64-browser-1793062373807216323-1771584`, ran the corrected ELF above.
The actual HTTPS page rendered and the baseline passed. QMP acknowledged 23
physical input commands, but the preedit barrier did not pass and both controls
remained empty. The 290-second timeout and unavailable browser acceptance result
are preserved; QMP acknowledgement alone is not guest input acceptance.

`trace-owner.py` adds scalar-only diagnostics to a disposable Spark source. It
reports the first three input-service entries and first 64 dispatch results,
without changing queue handling or acceptance. The separately linked diagnostic
ELF is `bba250dc63c12d2c1caa5691dd057b34006e71c6df488ed141ccd34804cc224a`.
Its guest also timed out at 290 seconds. Terminal evidence is in
`evidence/trace-01/`, invocation `run-1793062887861935931-1868433`, guest
`x86_64-browser-1793062889991301524-1868433`. The first three service-input
iterations were recorded before the HTTP response, but no frontend command
dispatch was recorded despite the 23 acknowledged QMP actions. This narrows the
next investigation to polling/delivery before dispatch; it does not establish
whether devices have pending events or the outer browser pump stops returning.
The first failure is preserved separately. No browser interaction acceptance.

The reviewed polling correction is recorded in ADR0081 and
`audits/2026-10-27-browser-input-polling-source.md`. Spark2
`/tmp/aluminos-browser-input-queued-01` retains the missing-API red, six passing
tests, and the failing nested-delivery mutation. Exact source hashes and actual
x86 link/layout logs are in `evidence/queued-01/`. The production ELF is
`c644eab32248a63a74af6cc030e1041c08843eb229130216df48be8b1996bad9`.
The next disposable guest reuses the unchanged 38-action scenario and preedit
barrier; it cannot become accepted merely by finishing boot or rendering HTML.

That queued-delivery guest also timed out with empty controls. Its terminal
result, serial, QMP transcript and actual captures are retained in
`evidence/queued-guest-01/`, invocation `run-1793063677661289870-2014012`, guest
`x86_64-browser-1793063680011079108-2014012`. The polling placement correction
is not sufficient evidence of the actual delivery failure's root cause.

`query-device-diagnostic.py` prepares the next read-only observation in the same
single QMP pump: enumerate authentic virtio paths, query active mice, inspect
both input status/event queues, and sample registers before/after injection.
It preserves the exact kernel and input scenario. These queries neither inject
guest edits nor relax any screenshot/clock/acceptance criterion.

The saved hardware frame identifies a real first-pointer fault in entry's
inlined queue access. Its old NativeView offset is 0xf8; the rebuilt class uses
0x100 after insertion of the refresh timer. `check-queue-layout.py` compares the
actual compiled objects on Spark: old pair fails, rebuilt pair passes. The
combined recipe now rebuilds entry too; `evidence/layout-01/` retains commands,
source/provisioned archive hashes and actual x86 link/layout evidence. Source
review: `audits/2026-10-27-browser-input-layout-source.md`.
Corrected ELF: `23a1cf08bb44d3296ecb00ca2a5bc1da3eb34585aee584cf7a9d798674ca6eb8`.

## Native shell window switching (source checkpoint)

`Seat::batch_registered` routes native Alt+Tab/Alt+Shift+Tab through the existing
Registry. A held gesture captures one fallible snapshot of native window IDs;
closing/retired IDs are skipped and reopened IDs require a new gesture. Preview
raises are removed from committed MRU before the selected window is raised, so
A → preview B → preview C → commit C returns to A on the next gesture.
Escape restores the original live selection; pointer input commits the preview
and ends cycling until Alt release. Asynchronous composition focus remains
authoritative. Output/report loss cancels the gesture and balances owned edges.
Both Alt keys and still-physical Shift are tracked independently. Snapshot
allocation refusal consumes only its Tab pair, preserving normal Alt release
and existing pointer capture. The ordinary non-shell batch remains unchanged.

The ARM source checkpoint has executable Registry, production Seat queue and
extracted production `State::route_input` tests. The last fixture uses real
Desktop/Seat with display/chrome ports, including the single-body independent
cursor fastpath, round-trip focus damage, revision/preedit updates and unchanged
ordinary-key behavior. It does not substitute for a rendered guest gate.

Run on the assigned remote ARM checkout, with two compiler jobs:

```sh
PATH=/home/crab/.cargo/bin:$PATH CARGO_BUILD_JOBS=2 cargo test -p aluminos-desktop
PATH=/home/crab/.cargo/bin:$PATH CARGO_BUILD_JOBS=2 cargo test --manifest-path tests/browser-input/Cargo.toml --target-dir target/browser-input
python3 -B scripts/arch-check.py --root .
```

Spark2 raw results are retained under
`/home/crab/Projects/AluminOS-workspace-20261031-688be682/artifacts/alt-tab/`.
`seat-red01.log` records the old production path forwarding Tab without native
focus change. `seat-state05.log` retains the combined asynchronous-focus/output
reset failure; `seat-state06.log` passes all 45 input/route tests after correcting
late muted-Alt cancellation reset. The complete Desktop suite passes in
`model05.log` (56 tests); the ARM kernel typecheck passes in
`kernel-check01.log` using already frozen read-only browser inputs. `policy01.log`
retains two baseline fixture-budget omissions corrected on newer main;
`policy02.log` passes after rebasing onto c2503110. No new
Alt+Tab guest/runtime acceptance or candidate promotion is claimed here.

Coordinator review also exercises output reset followed by authoritative shell
focus before deferred restoration. The old path stole that focus; the fix keeps
the pending reset aware of the new focus. Spark2's separate
`AluminOS-alt-tab-parent-20261101/target/alt-tab-parent01/` retains the failing
`reset-focus-red01.log` and passing `input-green01.log` (46 tests) and
`desktop-green01.log` (56 tests). No guest ran in this review.
