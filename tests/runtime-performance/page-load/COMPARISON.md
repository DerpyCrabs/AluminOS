# Goal 1b: native service qualification and page-load comparison

Endpoint/backing audit (2026-10-29): native serial paint markers are not bound
to the selected screenshot, whereas Linux uses screenshot receipt time. The
100ms capture cadence cannot support precise comparison of short loads. Linux
also retains a long-lived VM with resident host RAM backing while native boots
a fresh QEMU per trial. See [current evidence and required corrections](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/comparability-audit.json).
These are methodology limitations, not measured OS improvements.

Profile correction (2026-10-29): navigation-window cycle attribution below requires revalidation. The recorder did not explicitly select the clock used by the host monotonic window filter. Raw captures are retained; old window percentages must not support performance conclusions. Wall durations and visual reviews are unchanged. See [clock evidence and correction](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/profile-clock-correction.json). The subsequent goal of reproducibly beating Linux remains incomplete.

Fixture correction (2026-10-29): the index requests `/resources/statistics.js` outside
the authenticated Speedometer2.0 subtree, and the old fixture returned 400. The final
comparison must serve the original resource from the same pinned revision and
rebaseline every configuration. Historical times below describe that incomplete
fixture, not final complete-load acceptance. See
[resource evidence](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/fixture-resource-blocker.json).

The complete pinned fixture is now served and has passed a real native4 navigation
with HTTP200 for that resource and no missing-script error. See
[fixture validation](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/fixture-complete01/native4/review.json).
Every configuration still needs a new baseline; the tables below are historical
diagnostics, not current acceptance evidence.

The earlier qualification recorded60 visually accepted page loads from62 attempts,
the10,000-request guest, and one native4 regression control. The subsequently
discovered fixture and profile-clock defects prevent treating that collection as
final acceptance. Ordinary resource connection failures also remain a recorded
reliability limitation.

## Page-load results

Seconds, ten visually accepted trials per cell. p90 is nearest rank (the ninth sorted observation). Every attempt is retained; statistics are conditional on successful visible loads.

| Page | Configuration | Median | p90 | Accepted / attempted |
| --- | --- | ---: | ---: | ---: |
| Speedometer index | native1 | 1.89 | 2.57 | 10 / 10 |
| Speedometer index | native4 | 1.88 | 1.89 | 10 / 10 |
| Speedometer index | linux4 | 0.13 | 0.14 | 10 / 10 |
| Google consent | native1 | 10.78 | 11.18 | 10 / 10 |
| Google consent | native4 | 6.69 | 10.62 | 10 / 12 |
| Google consent | linux4 | 1.73 | 1.78 | 10 / 10 |

Native4 Google attempts04 and09 displayed a broken logo and logged an ordinary resource connection error. They are rejected, not overwritten. Attempts11 and12 complete the ten accepted loads. The low-level cause of those connection failures is unresolved; this is not a zero-failure reliability claim. The accepted native1 Google outlier of24.99s remains in the data.

The native index medians are nearly equal. Google is faster in native4 in this sample, while Linux4 is faster on both pages. This changes CPU count for all existing homes, including the raster pthread; it is not an HTTP-only ablation. Google is live, and Linux was collected as a separate block. No statistical significance or causal attribution to HTTP alone is claimed.

## Definition and controls

The endpoint is the last changed displayed frame before at least two seconds of visual stability. The confirmation interval is excluded. Failed/blank/degraded visible loads are rejected by capture review. Capture spacing is approximately100ms. Native timestamps navigation immediately before the unchanged ABI and paint after scanout; Linux timestamps the WebDriver navigation request and selected QMP capture. These endpoints have different transport/observation overhead and do not promise sub100ms comparative accuracy.

Each native attempt boots a fresh guest. Each Linux attempt starts a fresh stock WebDriver/Ladybird process and separate cache/config directories. Both first load the same empty HTTPS fixture because the frozen native entry ABI accepts HTTPS only. Engine initialization is excluded; target resources/cookies are cold, while the fixture origin has already been visited. OS/host disk caches are not flushed.

All runs use spark-3, ARM virt-8.2/GICv3/KVM/host CPU,8GiB,1024×768 display, actual960×668 content and DPR1. Native4/Linux4 vCPUs occupy host cores5–8, native1 core5; helpers use9. Only one measured VM runs at a time. Linux retains its existing stock multiprocess/Qt/Xorg and WebDriver differences from the SMP comparison. Its browser, WebContent, RequestServer and ImageDecoder binaries are rehashed.

## CPU attribution

Observed-navigation windows,99Hz guest-cycle sampling, authenticated QEMU vCPU TIDs. Percentages weight sampled cycle periods; leaf-symbol classification is diagnostic, not exact wall-time accounting. Window boundaries have approximately100ms observation uncertainty.

| Native4 page | CPU0 | CPU1 | CPU2 | CPU3 | Network/TLS-classified samples on CPU2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| speedometer | 86.77% | 4.45% | 5.14% | 3.64% | 7 |
| google | 82.26% | 13.98% | 3.21% | 0.54% | 74 |

All classified native4 network/TLS samples are on CPU2; corresponding native1 samples are on CPU0. Small service sample counts limit precision. The full per-CPU reports and raw perf data remain on spark-3; compact accepted-trial profiles and provenance hashes are retained here. ImageCodec stays owner-local because the frozen archive creates no decoder thread. This is an archive-ABI limitation, not a placement decision or evidence of parallel decoding.

## Ownership and qualification

- The existing narrow runtime-device handoff and owned Manager transfer were already present at the starting revision44d2d1a. No Device or Host was marked Send. CPU0 init/config revocation, CPU2 authority, sticky quarantine and DMA retention are covered by [the device gate](../smp/stage4-device-handoff.json).
- The new real `smp-http-stress` guest passed on spark-3:10,000 requests,8,971 complete responses,997 cancellations after live headers,32 requests pending at shutdown, exactly10,000 terminal callbacks on CPU0, and worker join exit0 on CPU2. [Evidence](../smp/goal1b-stress.json). The original panic fixture remains separate.
- Exact navigation exposed an existing retained-surface failure. The frozen adapter can acknowledge an obsolete bitmap without replacing the displayed Image. The OS now snapshots displayed content when replacement stores are created, retiring its old reader while preserving pixels. Normal paints retain the direct lease path. SurfacePool still rejects other readers; no archive or foreign-pointer authority changes. [ADR0097](../../../adr/0097-native-render-surface-leases.md) and [rejected diagnostic](../smp/goal1b-surface-failure.json).
- Ten native4 index loads and the Google attempts exercised the corrected navigation path with no guest fatal error. All42 native attempts rehashed78 frozen inputs and used the same Rust/build sources within the matrix. The matrix includes the snapshot cost and excludes diagnostic trace logging.
- Targeted spark-3 host checks passed121 tests with5 existing ignored tests; source/budget policy passed. The only new unsafe block belongs to the focused request-copy probe, raising its lexical budget10→11. The snapshot path is safe Rust and its State flag is CPU0-only.

## Regression control and ADR disposition

The one executed final native4 control completed **31.02runs/min**,10iterations,16suites and480finished steps at960×668/DPR1. The final capture was visually inspected. This is+0.10% relative to the prior30.99 control, not a statistically established change. Its78 frozen inputs were rehashed after completion, production Rust/build sources match the page matrix, and a per-CPU profile is retained. [Control evidence](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/evidence/control/evidence.json).

Two preceding build attempts failed before guest boot because GitHub reset the Limine download; neither executed Speedometer. The successful build used a retained archive through optional `ALUMINOS_LIMINE_ARCHIVE`, checked against the unchanged SHA-256 pin and extracted EFI pin. This build-only xtask change was followed by a passing xtask recheck and source policy.

ADR0115–0117 were already accepted for the recorded ARM/KVM scope. ADR0108 retains the multi-CPU cross-reference and now removes its stale draft-blocker statement; ADR0116 correctly describes VAAE1IS as all-ASID/all-level. ADR0118 is accepted for the owned native HTTP scope and this Goal1b qualification. ARCH-SMP-003’s HTTP placement concern is addressed by the owned transfer and CPU2 profile. The frozen decoder restriction is explicitly retained.

The prior independent audit covers the base ownership implementation. This follow-up snapshot correction has focused tests, real guest qualification and implementing-agent source review; no new independent review is claimed.

Existing scope limits remain: generic foreign/masked panic is fail-stop, x86 stays single-CPU, and presentation-specific shared-mapping-lock contention has not been isolated. No default artifact is promoted.

## Evidence

The archived `/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/evidence/` directory contains all62 attempt measurements/captures/reviews, successful-trial profiles, summary, cycle attribution and verification records. Rejected attempts are explicit in `summary.json`. Raw source/build/serial/QMP/perf data remains at each recorded spark-3 guest path. The initial failed source matrix and diagnostic pilots remain outside the final table.
