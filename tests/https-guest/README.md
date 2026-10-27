# Native HTTPS guest focused tests

These standalone tests compile the pure helpers directly from
`kernel/src/network_guest.rs`: exact request identity, response status/framing,
every two-part split, bytewise delivery, every truncated prefix, body/nonce
corruption, bounds, and owned ciphertext retry/order through backpressure.
They do not substitute mocks in the guest driver and do not establish TLS,
device, launch-proof, wall-clock, or guest execution correctness.

**Actual TLS driver guest verification is pending**, owned by the parent task.
The guest emits its HTTPS marker only after real TLS-authenticated HTTP headers
and the exact nonce body. The caller owns the subsequent DISPLAY PASS decision.

Run `python3 tests/https-guest/verify-spark.py` only in a frozen disposable
`https-guest.*` snapshot on Spark 2/3. It uses at most eight Cargo jobs, checks
three deliberate behavioral regressions fail, restores the source, then runs
the green suite. No local build/test, VM, or ARM target is invoked. Host-native
unit tests on an ARM runner are distinct from an ARM kernel target build.

Parent x86 integration must include `network_guest` under `test-network` and
call its frozen `run(host, device, boot, route, endpoint, wall_elapsed, serial)`
entry. A compile/link result alone is not actual guest verification. No parent
source is patched by this fixture.

Recorded helper evidence: Spark 3 (`spark-acb5`), isolated snapshot
`/home/crab/Projects/https-guest.CjVaglOZ`, nightly-2026-10-26. Nine tests passed;
the three mutation-red runs failed with test assertion failures as intended.
See `evidence/green.log`, `evidence/red-*.log` and `evidence/inventory.log`.
Native x86 entry compilation is not covered by those logs; parent module/call
wiring was not yet present at the time of this verification.
