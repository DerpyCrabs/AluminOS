# ARM Google diagnostic case

Invoke `scripts/remote.sh run --target aarch64 --case browser-google`.
The default deadline remains120 seconds. This explicit case is ARM-only and
builds `test-browser-google`, including `test-browser`. It reuses the browser
archive freezer, owned resources, real network firmware contract and KVM/slirp
binary selection. Parent kernel code selects URL, origin policy and trust roots.

QMP starts the guest through the existing capabilities/cont handshake, then
requests real screendumps every5 seconds independently of the fixture READY
parser. It retains `browser-google-NNN.ppm`, all serial/QMP records and latest
acknowledged `display.ppm`. A missing early framebuffer is recorded as a QMP
error and retried; it cannot become screenshot acceptance. Concrete serial
fatal markers request one final capture followed by QMP quit. Otherwise the
finite deadline kills/reaps QEMU through the existing owner loop.

The Google variant skips the fixture's nonce-bound HTTPS-response verifier;
fixture HTTP success and a nonempty screenshot never establish search success.
`diagnostic-outcome.txt` says `unverified`, classification returns an error, and
the remote command exits unsuccessfully until actual Google search interaction
has been verified through a separately implemented acceptance path. The normal
browser case and its x86 physical input/IME acceptance remain unchanged.

Focused verification ran only on Spark1 with pinned nightly-2026-10-26:

```
CARGO_BUILD_JOBS=8 cargo test --locked -p xtask --test browser_google --bin xtask google -- --nocapture
```

One case/configuration test and two diagnostic-classification tests pass.
Evidence is in `evidence/browser-google/google-tests-02.log`. This harness test
does not claim a Google guest, network, rendering or physical-input success.

During a live diagnostic, the parent may append newline-terminated JSON arrays
of QMP input events to the guest log directory's `google-input.jsonl`. The
harness sends only `input-send-event` (at most64 events/array) and records the
commands and ACKs in qmp.jsonl. This permits physical click/key experiments
after inspecting a genuine capture. These commands do not grant acceptance.
