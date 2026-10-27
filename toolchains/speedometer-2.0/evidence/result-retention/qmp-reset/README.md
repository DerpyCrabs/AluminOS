# Reset after acknowledged owned QMP quit — transport fix

The genuine completed Speedometer run's retained QMP transcript ends with an
explicit host quit request, SHUTDOWN(guest=false, reason=host-qmp-quit), and its
empty-success quit acknowledgement. Protocol::pump previously required the
independent screenshot_checked flag before tolerating a subsequent socket reset.
Diagnostic captures intentionally leave that flag false, causing clean teardown
to be reported as a QMP error after the result and actual scanout were retained.

The production change is limited to xtask/src/qmp.rs:

- Treat ConnectionReset as closed transport only after stage3, display mode,
  explicit quit requested and strictly empty-success acknowledged, exactly one
  clean host-qmp-quit shutdown, no rejected lifecycle event, pending command or
  partial buffered JSON.
- Remove screenshot_checked from that transport condition. Never set it here.
- Reject malformed quit acknowledgements rather than granting the ACK flag.

Focused tests cover checked and unchecked captures; unchecked transport closure
still fails the visual display classifier. Missing/unacknowledged/unrequested
quit, malformed/wrong ACK, missing/wrong/duplicate shutdown, rejected lifecycle,
prestart, nondisplay, pending commands and partial JSON remain errors.

The third test replays the exact final outbound/inbound records from
`tests/arm-speedometer/evidence/2.0-completed/qmp.jsonl`, followed only by a
synthetic ConnectionReset from an in-memory Read implementation. The replay log
must equal the retained tail byte-for-byte. It asserts screenshot_checked stays
false and the Speedometer classifier stays unverified. This tests transport
handling only and neither reruns nor newly accepts the benchmark.

Fresh Spark3 checkout:
`/home/crab/Projects/AluminOS-runs/speedometer-qmp-reset.Zp0aBr8H`

```
CARGO_BUILD_JOBS=2 cargo +nightly-2026-10-26 test --locked -p xtask --lib qmp::tests::reset_after_ -- --nocapture
```

All three focused tests passed. No QEMU, server or guest was started, and the
live frozen Google guest was untouched. Test log, source/toolchain/lock identity,
original transcript identity and unmodified tail are retained here. No kernel,
archive, classifier, completed raw artifact or activation lock was changed.
