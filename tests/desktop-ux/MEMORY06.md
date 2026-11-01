# Memory06: fresh compiled-client staging

Status: **released attempt stopped on host-fixture admission before any guest**.
One eager image built; no reserve build or guest followed. The failed admission
is not a guest workload result or allocator qualification.
Memory05's failed/unqualified pair and immutable 9ed/9bab/ce37 inputs remain
unchanged. This is a new full-workflow experiment, not a retry or relabelling.

Spark1's owned root is
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0`.
The new source snapshot/manifest are `target/memory06-source02/`; exact source,
helper, fixture, candidate and future command pins are in
`target/memory06-stage02/plan.json`. Parent review/release is required before
either image build or guest. A changed input requires a new plan.
The earlier557 source and976 plan remain intact and unreleased in the01 paths.

## Released build and admission failure

The parent released source6780c8d7, manifest
`11601dfa05e7a19713e84498fe227effb4cef7dde471bf552dcd13010dd14516`
and plan `84fe69a20fb285418a795149d06aec367c81fbc98f54c80346c0d47bb173e03c`.
Their original staged metadata remains historical; authorization is separately
retained in `target/memory06/release.json`. No rebase or frozen-source edit
occurred. Source verification and the two-job legacy eager build passed.
Actual kernel SHA is
`00425988474f793f7e8db24de9814a9ca112471f047317f0e9d0b68d858353e1`;
actual build source equals116. The actual cb26 native manifest is854eff24,
and the compiled reachable-client/kernel ABI gate passes with66 client/67 served
files. Tool/runtime/shell/payload hashes and fixed-port binds pass. These are
build/static/admission observations, not runtime clipboard acceptance.

Before launching, a further admission inspection found the staging freeze had
incorrectly set every library payload to mode0444, including editable
`arm-notes.txt`. Effective write access fails although the containing directories
are writable. The byte/hash check had omitted this permission requirement.
The earlier byte/source `eager-prelaunch-auth.json` is retained and explicitly
superseded by `fixture-admission-veto.json`; it does not authorize launch.
No file modes were repaired, no probe or guest was retried and no dependent
reserve build started. Whether a particular backend operation uses replacement
or direct writes is not inferred from this host admission failure.

Retained artifacts: `target/memory06/{build-eager,eager-build-wrapper.log,
eager-build-exit.json,eager-source-verify.log,eager-prelaunch-auth.json,
eager-compiled-abi.json,fixture-admission-veto.json}` and build invocation
`target/xtask/logs/run-1793496713393863631-2782774/`. The checker uses a separately
authenticated read-only copy of Apps' Bun/parser in `target/memory06-tools01/`.
The staged pair fixtures,557/678 snapshots,976/84 plans and all Memory05 data
remain unchanged. Future fixture changes and image reuse require a new reviewed
checkpoint; the original no-repair/no-retry release was stopped as declared.

## Host-only fixture correction staging

The separately authorized correction creates new fixtures in
`target/memory06-fixtures03/{eager,reserve}`; it never chmods or repairs the
original pair. `fixture_admission.py` is a standalone host runner, deployed only
under `target/memory06-host-admission01/source/`. The remote checkout and guest
source stay exactly116, so the existing eager00425988 image is retained and a
future reserve build must still use678/116. New host source hashes and mode
receipts are separate from that guest-source identity in
`target/memory06-stage03/plan.json`. No reserve build or guest is released here.

Each closed fixture receipt binds every regular file/directory path, UID/GID,
mode, link count and inode/device; files additionally bind exact bytes. Immutable
backend/assets/config are owner-readable, nonwritable, with execute only where
needed. Fresh library files are0600 and library/state directories0700; state is
initially empty. Admission requires actual effective read/write/traverse access,
rejects symlinks/special paths and foreign ownership, and rejects hardlinked
mutable payloads. New payload inodes are independent of both donors and the
other arm. Recheck the pinned receipt immediately before any future launch;
it is an initial-state admission, not a post-workload equality assertion.

Focused controls are retained in `target/memory06-stage03/fixture-controls02.log`:
seven pass, with one actual foreign-UID creation test skipped because the runner
is unprivileged; UID and GID mismatch rejection both execute. The first control
run's inode-reuse test failure is retained in01; the test now keeps the original
inode alive before replacement. No backend/schema service, old passing suite,
image build or guest is repeated. All earlier failed setup/workflow results and
frozen snapshots/plans/modes remain unchanged.

Both arms retain the explicit cb26 eager and099c reserve descriptors in
`target/memory05-inputs01`, authenticated read-only. No runtime composition or
default changes. Their only runtime delta remains libc occurrences421/422;
all426 member names/order and77 other runtime leaves must match. Both use the
same new source, legacy idle, one KVM CPU, 8192MiB and1920×1080, at most two build
jobs and fixed eager/reserve order. Existing shell3, backend6d1a4cfa, six original
payloads, ordinary browser document and pinned QEMU/firmware/audio remain intact.

The new client is a read-only owned copy from Spark3's
`AluminOS-apps-20261031-c2806582/artifacts/derp/clipboard-abi01/fresh`.
Its entry is `assets/index-Dw_jPApg.js`, SHA
`fad0a97cfc6ce13a43be44738ca44099ed2a28d169b8942461e702fa5a1bcc9e`;
provenance SHA
`9d4f0fca8d133906bcb9f52fc1f2d8a6d7c098d94b7a6d6ebd69c8547421400e`.
The input-source manifest is ccfcb3b4, compatibility matrix48d90972 and reviewed
controls receipt e94e82a9. Copies are in `target/memory06-apps-inputs01/`.
`inputs-receipt.json` authenticates these pins, all66 client files, postbuild
audit, build.py/Bun provenance, current paste/Bindings source and the retained
actual Memory05 kernel/source link proof. The compiled graph has one read,
two complete calls and three adapter call sites. This is static compatibility;
the future new kernel still needs actual byte/link/source authentication.

`closed_frontend.py` validates the pinned build map before provisioning and
verifies all67 served files after the existing fixture transformation. Only
`dist/client/` is removed from manifest keys; only the existing ordinary HTML
document is added. Eight remote controls pass, including64-vs66, missing/extra/
changed bytes, wrong pins/prefixes/paths, links and document collision. Both
fresh pair libraries/state are independent and have not been served or edited.

A separate host-only schema attempt01 failed in its final no-reuse port bind,
after owned process wait but before HTTP transcript flush. Preserve its script,
log and fixture; no actual HTTP transcript claim follows from that attempt.
Read-only diagnosis found PID gone and only TCP TIME_WAIT, not a listener.
The separately authorized corrected attempt02 uses a fresh ephemeral port and
persists/hashes every exchange, including errors, before any cleanup check.
Four executable controls distinguish TIME_WAIT from live processes/listeners
and verify error-response retention. Attempt02 passes actual copied-backend
copy/move POST/poll response schemas and exact payload checks; seven exchanges
are retained. Owned exit0/reap/proc-gone pass; bind EADDRINUSE is explicitly
classified from the retained TIME_WAIT-only socket rows. This ephemeral host
probe neither invokes nor replaces the native bridge and cannot qualify native
clipboard completion. Fixed guest ports18444/32500 retain their original
bounded bindability requirements.

Raw controls/probes/commands and receipts are under `target/memory06-stage01/`,
including `closed-controls01.log`, `backend-schema-controls01.log`, failed
`backend-schema01/` and corrected `backend-schema02/{http,result.json}`.
Remote regressions: `python3 -B tests/desktop-ux/test_closed_frontend.py` and
`python3 -B tests/desktop-ux/test_backend_schema.py`.

## Required future qualification

Verify frozen source before each build and compare both actual build manifests.
Authenticate actual candidates/member delta and identical fresh client, fixture,
shell, runtime/tool/firmware bytes before each launch. Require strict actual
initial VNC/native/Page extent plus current overlay/raster before first input;
use the fixed populated-input locator without clearing/switching the URL first.
No dimension-only fallback, synthetic generation, input retry or threshold change.

All eleven ordinary stages are mandatory: initial Library, second Library,
browse, geometry/focus, PNG rotate/original/reopen, text/exact save, existing
complete waveform gate, clipboard copy/move, ordinary HTTPS, independent Google
and ordered window cleanup. No subset, skipped/blocked outcome or wrapper exit0
can qualify. In addition to normal pixels/ACK/host-byte gates, clipboard requires
actual native read and accepted successful complete receipts for the same view/
generation, real POST and successful completed-job poll for each transfer, exact
copy/move payloads and preserved original source. Production adapter and native
bridge stay unchanged; static strings or host-only requests cannot satisfy this.

The observation followup is executable in `clipboard_completion.py`, called by
minimal `Flow.clipboard` hunks. Fresh action serial/request offsets exclude old
evidence. One typed read and one later accepted successful completion must have
the same view and clipboard u64 epoch, expected copy/cut flag and count1. This
epoch is independent of connection revisions. One successful guest POST and one
unique guest poll job identity are required; order is checked within each log,
without invented cross-stream timestamps. A direct read-only HOST final-job GET
follows native completion. Its raw status/body/digests are persisted before
asserting matching id/operation, completed1/total1, skipped0/errors empty and
payload byte counters (copy equals payload length; fast move may report0).
HOST evidence has a separate namespace and cannot substitute for guest IO.
No subsequent cut/open input occurs before this gate and the existing byte,
paint, geometry/current-overlay, pixel and action/ACK qualifiers succeed.
HOST verification failure stops the action without a request retry.

Followup regression/affected-flow logs are in `target/memory06-stage02/`.
Reproduce remotely with `python3 -B -m unittest discover -s tests/desktop-ux
-p test_clipboard_completion.py`. Old01 schema/setup evidence remains untouched;
no backend probe or unchanged twelve admission controls are repeated here.

Require every stage and both workflow/owned-process cleanup independently.
Retain all failures. Stop the pair on helper/admission/host failure. An eager
native OOM/fatal may continue to the declared reserve arm only after classifying
the native failure, retaining the existing-peer bounded diagnostic and proving
owned cleanup plus fixed-port admission. No second QMP peer, rescue or retry.
Fresh per-run TLS/nonce/clock/VARS and fixture state are required. No additional
timing/CPU/glyph/media matrix, RAM increase, asset switch, native-runtime edit,
default promotion or Linux-relative claim belongs to Memory06.
