# ADR0082 — Native browser end-to-end verifier

Status: implemented; complete fresh x86 command passed (2026-10-27).

The corrected-layout diagnostic visibly completed real system acute composition
and clipboard transfer in native Ladybird. Its overall result was still a
failure: the diagnostic did not publish final screenshot evidence to the existing
QMP teardown contract, and reset after acknowledged quit was rejected. Preserve
that result. Production acceptance must use a fresh source snapshot and kernel
build, never substitute that reused diagnostic ELF.

The explicit command is:

```sh
./scripts/remote.sh test --target x86_64 --case browser --timeout 290
```

Browser stays separate from the historical default case matrix. Current target
work is x86-only by user instruction; this does not establish ARM/browser or
whole-goal acceptance. The command runs focused Browser host tests plus shared
QMP protocol/bin tests, the actual HTTPS fixture test and the architecture policy
scan. It does not rerun unrelated dual-target component suites. The normal
snapshot/provisioner/build/layout/firmware/closed-FAT paths are unchanged.

`xtask::browser` validates successful real startup and request-one status/body/
completion ordering. HTTPS fixture evidence must identify exactly one GET
`/browser` with the invocation nonce and its successful response. Existing
certificate-validity, wall/monotonic time, QMP resume and 300-second checks remain.
The guest marker says startup ready, never that a host-observed interaction passed.

The sole existing QMP pump gates 38 physical pointer/key commands on five actual
screendumps: initially empty controls, source DOM focus, transient system acute
preedit, destination DOM focus, then café in both controls. Commands exercise unset paste, empty undo and cancelled
beforeinput first. The served page sets the final green indicator only when both
actual DOM values equal café. No injected DOM script, synthetic guest image, or
serial PASS substitutes for these observations. The pinned page's ordinary event
listeners render its own state. Pixel checks establish page geometry, empty initial
regions, preedit underline, final indicator and text ink; they are not an OCR or
font-conformance claim. Actual captures require visual inspection as well.

Every QMP action is acknowledged before the next; no command after the acute
sequence is sent until its capture passes. Final scanout sets the existing
DisplayEvidence screenshot flag. Only then is quit requested. Existing process
reap/exit-zero/deadline/exact host-qmp-quit/ack checks remain; the already reviewed
post-quit reset exception applies without change. Partial JSON, pre-ack reset,
missing ACK, early process exit or wrong lifecycle still fail.

New host files contain zero unsafe. The existing Interaction ABI test crate is
now registered with its two real dependencies and exact 30-token ceiling: foreign
hook probes, allocator tracking, authentic callback/slice ownership and deliberately
invalid ABI inputs in subprocess tests. Its source and production bridge are
unchanged. This closes missing policy metadata, not a new runtime authority.

Spark2 `/tmp/aluminos-browser-acceptance.QL4HevKn` evidence:
- Three initial focused Browser tests pass, including an independent wire peer
  with successful, negative-ACK, reordered-ACK and missing-quit-ACK cases.
- Additional raster rejection test passes (stale phases, malformed raster,
  removed underline/indicator/ink).
- Shared QMP library and main-bin tests pass; real HTTPS page test passes.
- Removing the final physical key release by changing the command count from
  38 to 37 fails the sequence assertion. The production file is restored.
- Policy first reports the missing registrations, then passes after metadata
  correction. Both results are retained.

Logs: `tests/browser-harness/evidence/acceptance-0082/`.
Fresh guest result and capture identities will be recorded separately.

## First production run and clock-verifier correction

The fresh one-command run `run.ZwVo8tzt`, invocation
`run-1793065916372815643-2423755`, completed all three real captures, 38
acknowledged inputs, exit zero and acknowledged host quit. Its aggregate result
remains **failed**: the existing network clock command allowlist rejected
`input-send-event`. No retained result was rewritten.

Browser now validates exactly its reviewed input commands and successful ordered
acknowledgments before passing the remaining, otherwise unchanged transcript to
the network clock gate. Network/Cxx retain their original allowlist. The focused
Spark2 check passes against that actual failed-run transcript and rejects altered
coordinates, missing/reordered acknowledgments, STOP, RESET and extra RESUME.
This host correction is not a replacement guest pass; a fresh complete command
is required. Evidence: `acceptance-0082/clock-correction.log`.


## Cross-device focus barrier

The next fresh run `run.O7EFDOLP` passed preedit but left the destination empty;
its final retained serial report then records owned-mapping preflight Capacity
and fatal termination. This remains a failed run. Keyboard and pointer devices
are polled independently, so QMP command acknowledgment is not a guest focus
acknowledgment. The host now withholds paste until the real HTTPS page's focus
listener visibly changes the status color in `browser-focus.ppm`. The guest
receives no synthetic DOM operation. Exact completion still requires both actual
DOM values, text ink and clean teardown. No memory limit or failure check was
relaxed; long-lived mapping capacity remains a separate limitation.

Focused Spark2 tests verify the additional barrier, repeated failed captures,
wire order and negative pixel checks: `acceptance-0082/focus-barrier.log`.


## Bootstrap parser boundary

`run.b8taCUFU` ultimately passed its guest classifier with all 38 inputs and
clean teardown; the intermediate empty-source capture was not its final result.
The aggregate still failed because the bootstrap parser required a kernel TEST
verdict. Browser deliberately emits startup readiness, while the host determines
interaction success. Both bootstrap parsers now accept an explicit `--browser`
mode requiring exactly one successful, completed startup marker after their
unchanged register/tree/ACPI records. Ordinary images still require TEST ordering.
Missing, duplicate, failed or reordered startup and guest failure remain errors.
The Browser classifier and HTTPS/clock/scanout checks remain separate gates.

The subsequently started `run.7rLqPoe9` was explicitly cancelled to avoid
repeating this known post-processing failure. Inspection later established that
its fixture and QEMU child had already launched and survived cancellation; both
were then stopped using their exact owned checkout identity. No outcome from
that cancelled guest is accepted. The orphaned fixture caused the next attempt
`run.j1mlS9mI` to fail binding port 8443 before its guest launched. The retained
errors are unchanged; the port and owned child processes were checked clear
before retrying. Parser correction
checks used the retained successful guest serial plus negative fixtures on Spark2;
they are host evidence, not a rewritten aggregate outcome. Both source and
destination focus are now observed before sending their keyboard sequences.


## Complete fresh command

Spark2 `run.V8S2ay3t`, invocation `run-1793068749454244473-2943182`,
completed with wrapper exit 0. All five captures were inspected, all 38 inputs
acknowledged, actual HTTPS and bootstrap records verified, and QMP quit was
acknowledged with process exit 0. The final clock gate passed at 221.609 seconds
within its unchanged 300-second budget. All 609 checked source/code files match
the immutable source manifest. Exact artifacts and retained failures are in
[the evidence report](../tests/browser-harness/evidence/acceptance-0082/README.md).
This is parent verification, not an independent acceptance audit. Browser remains
an explicit x86 case; general operation, mapping-capacity endurance, performance,
ARM and whole-goal acceptance are not established.
