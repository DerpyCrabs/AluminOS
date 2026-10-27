# Official Speedometer 2.0 diagnostic scaffold

Invoke `scripts/remote.sh run --target aarch64 --case browser-speedometer`.
The explicit case is ARM-only, excluded from default matrices, and retains the
120-second default deadline. `test-browser-speedometer` includes
`test-browser-google`, inheriting the user-selected8GiB/v5 launch contract, capacity
profile, genuine archive freezer and resources. Other supported images retain
their existing profiles. Parent kernel code selects the initial URL and native
capture/result exports; this scaffold changes no kernel/src or board file.

The intended exact URL is
`https://aluminos.test/speedometer/`. The unmodified official
upstream defaults retain10 iterations across16 enabled suites (480 steps). Start
uses the real visible Start Test button through physical QMP input; there is no
autostart query or injected benchmark invocation. The first120-second run is diagnostic
loading evidence, not a completed benchmark or a score.

Instead of the fixture's small response server, this case starts the genuine
`toolchains/speedometer-2.0/server.py ROOT TLSDIR LOGDIR`. ROOT is fixed to:

```
/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5/Speedometer2.0
```

The script bytes must equal the harness's compiled source snapshot. The server
then authenticates every one of563 upstream files against the complete pinned
manifest before binding loopback8443; every served file is rechecked by that
unchanged server. Harness readiness requires its actual child PID, exact root,
revision, manifest hash, file count, bind address and service bounds. Failed
readiness kills/reaps the owned child through the same Fixture Drop path as the
normal HTTPS fixture. It is also killed/reaped after guest completion/error.

The existing fixture CA/server key/root generation, authenticated guest modules
and boot clock stamp remain in use. The fixture's nonce-bound response verifier
is skipped for this diagnostic case. Per-run `https/` retains:

* `prepared.json`, `files.sha256`, `speedometer-server.py` and source SHA256.
* `speedometer-config.json` with URL, root, revision, default iterations/deadline.
* `speedometer-verification.json` with the authenticated server readiness record.
* Real `requests.jsonl`, server stdout/stderr and the existing TLS inputs.

QMP reuses the established diagnostic periodic screendump and physical-control
branch: numbered `browser-google-NNN.ppm`, latest `display.ppm`, serial/QMP logs
and newline-committed physical input arrays in `google-input.jsonl`. It does not
read benchmark state through QMP. Fatal/deadline teardown remains unchanged.
`diagnostic-outcome.txt` remains `unverified`, and classification always returns
an error until actual guest completion and rendered review. The native completion
observer now supplies the original ten-iteration JSON; strict validation retains
`speedometer-result.json`, its SHA256, and a final guest screendump before owned
QMP shutdown. Focused synthetic parser tests are not benchmark evidence. HTTP200,
screenshots, text saying a score, or apparent result DOM markers cannot cause
this scaffold to accept a benchmark.

## Focused host verification

Only Spark1, pinned nightly-2026-10-26, at most8 build jobs:

```
CARGO_BUILD_JOBS=8 cargo test --locked -p xtask --test browser_speedometer --bin xtask speedometer -- --nocapture
```

Three configuration/classification tests pass: explicit ARM/default120,
Google-profile/contract equality and exact server-readiness identity with no
benchmark acceptance. An additional explicitly invoked host-only smoke test
uses an unchanged copy of the real authenticated official root at the same
absolute path, generates genuine fixture TLS, starts the owned server, fetches
the real index over verified TLS and checks its full-manifest SHA256. Dropping
the owner closes/reaps the server and the port becomes unavailable:

```
CARGO_BUILD_JOBS=8 cargo test --locked -p xtask --test browser_speedometer speedometer_owned_static_server -- --ignored --nocapture
```

That test passes. Logs/source pins are in `evidence/browser-speedometer/`.
No guest, benchmark execution, metric capture or full-run acceptance was tested
or claimed by these host checks. No server/upstream assets were edited.
