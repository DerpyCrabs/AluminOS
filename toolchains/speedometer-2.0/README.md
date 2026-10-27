# Official Speedometer 2.0 static input

Official published benchmark: https://browserbench.org/Speedometer2.0/
Authoritative source: [WebKit published subtree at the pinned revision](https://github.com/WebKit/WebKit/tree/67c14ad5dc159daa71b48d3a5a6d354edd87d7b2/Websites/browserbench.org/Speedometer2.0).

Revision `67c14ad5dc159daa71b48d3a5a6d354edd87d7b2` is the last official change
to this published subtree (the 2025 superseded-version notice). Subtree Git
identity: `130bc122746cfd3e79aa4485fd02091ce281c4a6`. The distinct modern
WebKit/Speedometer release/2.1 branch is not used as a substitute for 2.0.

`prepare.py` is restricted to Spark3. Supply a new destination; it fetches every
file at its exact official WebKit commit URL, verifies size and Git blob SHA1
against the pinned complete upstream-tree.json, and retains SHA256 for every
file. Up to eight downloads run concurrently; no build jobs or browser runs.
The whole official tree includes already-generated genuine workloads; no npm
installation or source/build/runtime rewrite is necessary. The exact metadata
JSON is itself SHA256-pinned. Official published core files are compared against
the pinned source during preparation and the identities recorded in prepared.json.

Prepared root on Spark3:
`/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5/Speedometer2.0`

Entry document: `index.html`; serve the complete tree beneath an authenticated
static root, preserving paths. JavaScript files are classic `.js`, with `.css`,
`.html`, `.png` and `.ico` assets. No rewritten autostart page or extra benchmark
instrumentation is included. Use the project's existing authenticated fixture
server with this root; its transport wrapper must not modify benchmark bytes.
Parent integrates the actual route, native observer and guest acceptance.

## Source-backed defaults and capture contract

The actual pinned `resources/main.js`, `tests.js`, `benchmark-runner.js` and
`index.html` are retained in evidence/source-contract for review.

- Start through the visible Start Test button (`onclick="startTest()"`), or the
  existing global startTest(). There is no startAutomatically query option.
  Query options are only unit, iterationCount and suite; retain the actual URL.
- Defaults: ten iterations, displayUnit `runs/min`, sixteen enabled suites.
  Seventeen suites are declared; FlightJS-MailClient is disabled by default.
  Each has three subtests, so suitesCount=16 and stepCount=480 by default.
  The benchmark iframe is 800x600; the page recommends visible viewport >=850x650.
- Existing global window.benchmarkClient owns `_measuredValuesList`. It is the
  authentic full result array: ten default iteration records, each containing
  tests, total, mean, geomean and score. There is no 3.1-style metrics getter.
- didRunTest increments `_finishedTestCount` after each completed subtest.
  Default completed count is 480, equal to stepCount. didRunSuites appends each
  authentic iteration record; didFinishLastIteration populates DOM summary.
- Completion DOM is `#summarized-results.selected` and populated numeric
  `#result-number`; this is not 3.1's `#summary.valid`. The source writes
  `#confidence-number`, detail iteration rows and `#results-with-statistics`.
  Preserve these strings and `_measuredValuesList`, iterationCount, suitesCount,
  stepCount, _finishedTestCount, displayUnit, title, URL and actual viewport.
- Score display comes from Number.toPrecision, so scientific notation is valid.
  Reject nonfinite/nonnumeric displays or missing/incomplete iteration records.
  Summary selection alone is not enough: browser history may select sections.
  Do not compute replacement scores or replace benchmark callbacks or clocks.

The retained preparation manifest and full-file SHA256 list establish input
identity only. No native browser run, completion, screenshot or score is claimed.
Existing Speedometer 3.1 evidence is preserved separately.

Preparation completed: 563 files / 16,034,159 bytes. All 17 suite entry documents
exist. A subsequent complete `sha256sum -c ../files.sha256 --quiet` passed on
Spark3. The official published index.html, resources/main.js, resources/tests.js
and resources/benchmark-runner.js are each byte-identical to the pinned source.
Full file manifest SHA256:
`72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f`.
Local evidence is `evidence/prepared.json` and `evidence/files.sha256`; the same
files are retained immediately above the prepared remote root.

## Focused authenticated server/harness verification

Passed on Spark3 in fresh retained checkout
`/home/crab/Projects/AluminOS-runs/speedometer20-harness.mTrDh9i2`, pinned
nightly-2026-10-26, `CARGO_BUILD_JOBS=8`:

```
cargo +nightly-2026-10-26 test --locked -p xtask --test browser_speedometer
cargo +nightly-2026-10-26 test --locked -p xtask --test browser_speedometer speedometer_owned_static_server_authenticates_serves_and_reaps -- --ignored --exact --nocapture
```

The two ordinary tests passed; the explicitly selected real server test passed.
The latter authenticates the actual prepared 563-file root, serves the official
index via owned HTTPS on loopback8443, verifies its pinned SHA256, and drops/reaps
the server. Loopback8443 was free before and after. Harness integration URL is
`https://aluminos.test/speedometer/`. Evidence and tested identities are retained
in `evidence/harness/`. No source correction was necessary. This is an actual
server integration test, not a native guest or benchmark completion.
