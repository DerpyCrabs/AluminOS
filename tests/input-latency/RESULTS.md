# Goal 3 input-to-flush comparison — 2026-10-30

These are QEMU host-clock **input-to-DOM-response-marker flush** measurements.
They are not physical photon times, vblank completion, or necessarily the first
visible glyph. The response marker changes in the fixture's actual textarea
`input` / panel `scroll` handlers. Both systems can paint a character before the
DOM handler updates this marker. No synthetic DOM events were used.

| System | Event | Accepted / attempted | p50 (ms) | p99 (ms) |
|---|---|---:|---:|---:|
| AluminOS, 4 vCPU | Textarea key | 200 / 200 | 111.974 | 119.885 |
| Linux4, stock Ladybird | Textarea key | 200 / 200 | 124.748 | 132.286 |
| AluminOS, 4 vCPU | Wheel scroll | 200 / 200 | 14.316 | 21.488 |
| Linux4, stock Ladybird | Wheel scroll | 200 / 200 | 13.888 | 27.960 |

Nearest-rank percentiles; no rejected samples in either completed run. Native
key p50 was 10.2% lower and scroll p50 was 3.1% higher. This single matched-protocol
run does **not** establish a general latency advantage from removing process
hops. The earlier `latency-native4-200` run used a different wheel policy and
collection protocol and is excluded from this comparison.

## Shared configuration

- Runner: spark-3, the same pinned QEMU aarch64 binary, SHA-256
  `0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446`.
- KVM, host CPU model, four vCPUs, 8 GiB RAM, 1024×768 output,
  modern virtio-gpu-pci, virtio keyboard/tablet. vCPUs pinned to host CPUs 5–8;
  QEMU emulator pinned to CPU 9. The other comparison VM was stopped/paused
  during each run. No simultaneous build was run during collection.
- The same local HTTPS fixture; two unmeasured warm-up key events
  (insert/backspace); 200 `a` presses then 200 alternating down/up notches;
  120 CSS pixels per wheel notch. The panel is focused for scroll trials.
- Separate press/release reports; measured release follows the verified capture.
  Deterministic seed 3 gives 40–100 ms inter-trial delays, avoiding fixed cadence.
- Identical QEMU trace events `qmp_enter_input_send_event` and
  `virtio_gpu_cmd_res_flush`, with `-msg timestamp=on`. Both endpoints use host
  `gettimeofday` microseconds. No guest/host clock subtraction.

## Differences and limitations

The Linux Qt/Openbox chrome leaves a 1024×697 CSS viewport with physical content
origin (1,91); native chrome leaves 1024×732 at (0,36). Fixture controls have the
same fixed CSS sizes and fit both viewports, but the viewports are not identical.
The stock Linux binary and frozen native port have their existing different
frontend/runtime paths; no browser implementation was replaced for the test.
Native receipt, paint-complete and flush-issued boot-clock serial stamps are
active and impose tracing overhead. Host screenshot collection is after the
endpoint, but the protocol deliberately serializes events rather than measuring
sustained typing. Two hundred samples and one run provide limited tail coverage.

Linux often performs an earlier full-output glyph flush. The analyzer excludes
it only when a hashed, independently decoded screenshot proves the sequence
marker is still unchanged, with no marker flush during that capture. Remaining
ambiguous flushes would reject a trial. Native partial flushes often separate
glyph and marker rectangles directly. Capture time itself never supplies the
reported endpoint.

## Evidence and replay

- Native: `../virtio-gpu/evidence/final-source-pair/run2/`
- Linux4: `../virtio-gpu/evidence/latency-linux4-200/`

Each contains raw trace, trials, capture hashes, PNGs, collection configuration,
live results and independently replayed `offline-results.json`. Native additionally
retains serial boot stamps, build/run commands and CPU affinity. Linux retains
restored QEMU argv/affinity, stock executable hashes and viewport metadata. The
Linux VM was returned to paused state after collection; its original saved
migration state remains on spark-3.

Replay either directory as `RUN`:

```sh
python3 tests/input-latency/trace_samples.py \
  "$RUN/input-latency.trace" "$RUN/input-latency-trials.jsonl" /tmp/replayed.json
```

Both final PNGs were inspected: the textarea contains typed text, the page
reports key=202 (including warm-up), scroll-events=200, and scrollTop=0 after
alternating scrolls. Native serial records 609 direct surface publications,
all with browser-compose-bytes=0 and copy-counter-delta=0, alongside 613 input,
613 paint-complete and 1846 flush-issued stamps. This demonstrates the tested
surface path, not universal zero-copy behavior for all overlays/window layouts.

The diagnostic native launcher still exits 1 because its separate Google gate
was not exercised by this local fixture; the collector and offline analyzer
both exit 0. Google interaction, IME overlay policy and independent architecture review
remain open Goal 3 gates. I12 remains unproven across the observed run variation.
The current native run uses authenticated keyboard/pointer IRQs and the existing
owner epoch/WaitDomain; it has no periodic input sleep cap. Independent delivery
of network, keyboard and pointer LPIs on CPU 2 is recorded in the serial log.
Fresh callbacks enter the ready queue; only BUSY retries retain the 1 ms delay.
See WAKEUP.md and proposed ADR 0122 for ownership and shutdown details.

The earlier compacted-backing run recorded guest receipt-to-marker-flush p50
11.772 ms / p99 26.536 ms. Those within-guest intervals motivated investigating
input wakeup; they do not prove a complete host-latency decomposition. Event-driven
wakeup is now exercised, but the newest scroll distribution still does not
establish I12 parity. No polling constant was reduced to improve the benchmark.

Earlier matched-protocol runs remain available:

| Evidence directory | Key p50/p99 (ms) | Wheel p50/p99 (ms) |
|---|---:|---:|
| `latency-native4-final` | 117.721 / 126.940 | 19.151 / 29.102 |
| `latency-native4-compact` | 116.430 / 127.179 | 20.181 / 32.728 |
| `latency-native4-ready` | 115.757 / 126.335 | 14.245 / 22.690 |
| `latency-native4-irq` | 113.524 / 121.980 | 14.681 / 22.505 |
| `latency-native4-stamps` | 113.650 / 121.902 | 14.647 / 23.385 |
| `latency-native4-span` (current) | 111.255 / 122.247 | 13.628 / 21.439 |

All have 200 accepted events per type and zero rejections. Compaction alone did
not establish a latency gain. Fresh delivery removed an unnecessary timer and IRQ integration removed periodic
input waiting; repeated cross-system runs
are still needed to characterize variance. The current source manifest and build
command identify the measured revision. Its final PNG is pixel-identical to the
previously inspected native final PNG.

## Fixed repeatability series

After the first `latency-native4-irq` run, two additional runs per system were declared in advance
and collected in order Linux2, native2, Linux3, native3. Every run is retained;
none was replaced or selected for its performance. Each has 200 accepted keys
and 200 accepted wheel events, zero rejected, with independent replay. Both
new Linux final images match the inspected Linux frame; both native final
images match the inspected native frame. Linux4 was returned to paused state.

| System/event | Run 1 p50/p99 ms | Run 2 p50/p99 ms | Run 3 p50/p99 ms |
|---|---:|---:|---:|
| Native key | 113.524 / 121.980 | 113.330 / 121.647 | 112.700 / 123.512 |
| Linux4 key | 124.748 / 132.286 | 124.852 / 133.829 | 123.446 / 132.774 |
| Native wheel | 14.681 / 22.505 | 14.915 / 22.542 | 15.623 / 23.408 |
| Linux4 wheel | 13.888 / 27.960 | 13.619 / 23.042 | 14.180 / 28.062 |

Native wheel p50 exceeds Linux in every pair, by 5.7%, 9.5% and 10.2%.
This repeatability check therefore does not establish I12. Key p50 and both
p99 values are lower for native in each pair, but three runs are insufficient
for a general population-level advantage or equivalence claim. The table shows
run-level variation; no pooled percentile hides the slower runs.

Additional evidence is under `../virtio-gpu/evidence/repeatability-irq/`, with
`linux2`, `native2`, `linux3`, `native3`, the collection recipe, red/green summary
tests and `comparison.json`. `compare_runs.py` verifies all saved summaries
against their samples and preserves ordered per-run results. Native repeats
record 609 and 610 direct publications respectively, all with zero composition
and copy bytes.

All three native rows use the same IRQ integration before the subsequent
mandatory timestamp-recording fix. Inspection found that receipt/paint/flush
records used the try-only diagnostic logger: contention could omit records.
The later fix uses the existing mandatory foreground console exclusion, while
capturing timestamps before console acquisition. Its separate pilot is not
silently substituted into this comparison. Host-clock samples above remain
independently validated; completeness of auxiliary guest stamps is checked separately
on the corrected build below.

## Corrected guest-stamp collection

The `latency-native4-stamps` run uses the mandatory-logging build: 200 keys and 200 wheels,
all independently replayed and accepted. Its final frame matches the inspected
native frame, and all 608 direct publications report zero composition/copy bytes.
There are 613 receipt batches, 613 paint stamps and 1844 flush stamps. The ordered
guest resource/rectangle list matches the complete final host-flush suffix.
All 400 measured inputs have the expected receipt and a unique paint stamp after
both that receipt and the preceding flush. Warm-up receipt counts are checked.

`guest_phases.py` produced `latency-native4-stamps/guest-phases.json`:

| Event / guest interval | p50 ms | p99 ms |
|---|---:|---:|
| Key receipt → paint | 110.554 | 118.642 |
| Key paint → flush issued | 2.672 | 3.587 |
| Key receipt → flush issued | 113.121 | 121.328 |
| Wheel receipt → paint | 10.984 | 18.832 |
| Wheel paint → flush issued | 3.470 | 4.644 |
| Wheel receipt → flush issued | 14.342 | 22.681 |

These are within-guest clock intervals, not host/guest timestamp differences.
Individual percentiles must not be added or subtracted to decompose a percentile.
Paint attribution uses a unique ordered interval, not an explicit browser-frame
identity; the analyzer rejects missing receipts, mismatched flush signatures,
clock regressions and ambiguous paints. Its tests preserve those rejection cases.

The result narrows the next profiling target: most scroll time is before paint
completion, with another few milliseconds between paint completion and flush
issue. It does not yet attribute that latter interval to DMA mapping, command
submission, or damage comparison. No new driver optimization is justified by
these intervals alone. The corrected run still does not satisfy I12.

## Contiguous mapping-span result

The earlier `latency-native4-span` run has all 400 events accepted and
independently replayed. The native mapper proves the whole original image lies
inside one retained active Normal/RW intention before deriving page-fragment
addresses. Images crossing intentions keep per-page translation; DMA domain,
aperture, mask and window checks still apply to every fragment. No pixel copy,
new address cache or weakened reader/flush exclusion was introduced.

The diagnostic pilots measured 769-entry mapping median 2.302 ms before and
0.020 ms after. The full optimized run records 605 such mappings, median
0.015552 ms. Records are emitted after flush completion. The corresponding
wheel paint→flush-issued interval is 2.047/3.147 ms p50/p99, compared with
3.470/4.644 ms in the preceding corrected-stamp run. Other work and scheduling
remain in that interval; this is not a claim that mapping alone predicts the
end-to-end difference. All 610 direct publications report zero composition/copy
bytes, and final pixels match the inspected preceding frame.

The latest wheel p50 of 13.628 ms is below the original Linux4 result (13.888 ms)
but almost equal to its fastest repeat (13.619 ms). The optimization is supported
by mapping measurements and end-to-end evidence; stable I12 parity is still
unproven. Do not select the favorable baseline or hide prior native runs.

The final source additionally distinguishes mapping-admission errors from a
span that crosses intentions: errors return immediately, while only the latter
uses fallback. The full run's source manifest precedes that error-path tightening;
a separate native pilot and x86 input-profile compile check verify final-source
integration. They do not replace the full-run performance evidence.

## Final-source verification pair

Two additional runs were declared before collection, with no source changes,
replacements or performance-based selection. Both accept 200 keys and 200
wheels with zero rejections and independent replay. Their source manifests are
identical; kernel/architecture/driver/UI Rust hashes match the local worktree.
The top table uses the second run because it is last in collection order.

| Event | Final run 1 p50/p99 ms | Final run 2 p50/p99 ms |
|---|---:|---:|
| Key | 112.796 / 121.015 | 111.974 / 119.885 |
| Wheel | 13.024 / 20.993 | 14.316 / 21.488 |

The second wheel p50 exceeds the original Linux4 baseline and its observed
repeat range. The first is lower. Retaining both results leaves I12 parity
unproven; selecting the favorable run would misrepresent the evidence.

Evidence: `../virtio-gpu/evidence/final-source-pair/{run1,run2}/`, with the
predeclared protocol and collection recipe alongside. Both final frames match
the inspected native image. Run 1 has 610 direct publications and run 2 has 609;
all report zero composition/copy bytes. Receipt/paint/flush stamp counts are
613/614/1847 and 613/613/1846 respectively. Every measured response has an
unambiguous guest phase sequence under the analyzer's stated ordering limits.
Linux4 remains paused. No source changes followed these collections.

## Retained Input02 glyph evidence audit

This is read-only endpoint design evidence from the separate fixed Spark1
legacy/deadline/legacy Input02 collection, whose wheel nonregression rule fails
as recorded in `../desktop-media/IDLE-IMPLEMENTATION.md`. It does not replace the
DOM-marker endpoint, repair its original 50ms failure, or qualify first-glyph
latency. No fixture, engine timer, collector or guest was changed or rerun.

All 600 key trials have textarea-overlap flushes before the DOM marker: in each
run 177 keys have one prior flush and 23 have two. Every flush through the verified
capture remains in the audit, including the two-flush cases and later updates.
There are no pre-marker captures. The independently inspected first-key raster
contains a real lowercase `a`; its glyph patch excludes the caret and changes
from zero to 63 dark pixels. Blank and first-key full PNG hashes respectively
`22131344b3b4fbca1c1a46504928dbc157fcbea2452c90d69d237a4810eda232` and
`360d144b4c31807f2ea7ed1ebde5bb90091f113ec4b9d0205dd24555858c5562`
match across all three policies. These post-marker pixels do not establish when
the glyph first became visible.

A future separate endpoint needs authenticated glyph raster content tied to a
complete publication history, explicit handling of two-flush/ambiguous cases,
and its own predeclared matched collection. It must retain every attempted trial
and cannot select the earliest rectangle as a passing glyph timestamp. Physical
text reset/warm-up inputs must also remain in its trace; the existing fixture's
100ms DOM-input debounce must remain unchanged.

Spark1 root is `/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
Raw audit is `target/glyph-audit01/{summary.json,complete-key-flushes.json,audit.log}`
with raster receipts and original Input02 capture paths. Exact offline
reproduction is `python3 -B target/audit_glyph_input02.py`; it reads frozen inputs
and only rewrites derived ignored audit output. No first-glyph percentile or
acceptance result was computed.
