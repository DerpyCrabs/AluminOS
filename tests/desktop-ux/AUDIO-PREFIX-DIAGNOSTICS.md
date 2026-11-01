# Exact audio-prefix observations

This records the earlier evidence-only checkpoint. The subsequent
[live baseline bug fix](AUDIO-BASELINE-FIX.md) supersedes its caller-policy
proposal; exact snapshot/parser-input evidence remains unchanged.

This source checkpoint adds evidence only. The consumed rf02 fixture, old HOST943,
admission920, guest, WAV, captures and unqualified result remain untouched. No
producer, runtime, OS, ARM runner or gateway change, guest/build/schema/service,
fresh fixture, certificate, FAT or new launch plan was made.

Both baseline and playback `wave_prefix` calls now use `audio_prefix.observe`.
It reads the eligible producer file once and passes that same immutable bytes
object to the unchanged parser. Before parsing it closes a read-only
`snapshot.bin` and `before-parse.json` under ignored
`flow/audio-prefix-observations/NNNN-{baseline,playback}/`. `receipt.json` records
the original result or exception even when parsing fails. Original exceptions
are re-raised; strict baseline failure, legacy continuation, callback pending
behavior, duration/nonzero checks and full waveform qualification are unchanged.
The new helper is included in required HOST source admission pins.

Each observation records SHA/length, HOST monotonic read/parse/start/end times,
path metadata before/after and descriptor device/inode/size before/after the
single read. This describes consumed bytes, not an atomic producer-file version.
A producer may grow or replace its path; the snapshot and parser input still
remain the same. Missing/non-file observations explicitly skip the parser,
matching the old `is_file` guard, and do not invent an empty byte snapshot.
Diagnostic classifications distinguish missing, zero-length, incomplete,
malformed/unsupported and parsed zero/nonzero frame counts. **No classifier
value controls readiness, acceptance, retries or guest input.**

## Remote controls and writer audit

Artifacts are on Spark1 under
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/audio-prefix-diagnostic01/`.
`controls01.log` passed 34 controls: 17 new snapshot/integration tests, ten
affected Flow stop tests, six admission tests and the existing44100Hz oracle
case. `controls02.log` passed the additional audited initial-header control;
unchanged passing controls were not repeated. The final new test file has
18 methods. Controls preserve exact bytes despite concurrent producer changes,
prove one read and identical parser object, retain failed/empty/incomplete and
valid-baseline receipts, distinguish missing data, and preserve strict/default
and existing owned waveform-finalization behavior. All producers are temporary
synthetic files; no real server or QEMU runs.

The read-only QEMU audit is in `qemu-audit/`. Source
`audio/wavaudio.c`, SHA
`39f693bfa8ce76fbd8c8cd15ff16c6ceef3335807378705337eede4c41800c0d`,
matches the retained pre-build source manifest for local QEMU8.2.2. Its recorded
build binary, current build binary and actual pinned runtime all hash to
`37194bd1f3474a2b04fe375e3259ac8d816a690c9a49799f864bd331c4b773ee`.
Compile entry, object, configure/build logs, source manifest and exact-binary
disassembly are archived. This is local build provenance plus machine-code
inspection, not a new reproducibility build or producer execution.

The writer opens with stdio, writes a44-byte initial header, and has no explicit
initial flush or buffer-policy call. Actual binary `wav_init_out` calls
`fopen64@plt` and `fwrite@plt`; the original audit's unaliased `fopen@plt` check
was false and is resolved explicitly by the retained follow-up. Finalization
seeks/writes lengths and closes the stream. Initialization therefore supplies
no explicit guarantee of immediately externally visible header bytes. This
does **not** prove what the earlier unrecorded live prefix contained or why its
parser failed; the post-quit44-byte file cannot reconstruct that observation.

Audit receipt SHA:
`679ba3124955d40f9b2d01310d98c5af3e7333e18b14e5ed230d6b4dc5af3d31`;
symbol follow-up SHA:
`a63b38afc620b8a6b453efe89bdf6f8a9d5f02626762dfadc88bbfa44d919432`.

## Proposed diagnostic baseline contract

After these controls and source/binary audit, the proposed baseline record is
`{snapshot identity, diagnostic state, optional format, optional frame count}`.

| Observation | What the baseline establishes |
| --- | --- |
| Missing, empty, incomplete, read error | No measured numeric baseline; preserve distinct state and available bytes. |
| Malformed/unsupported parser input | Exact rejected bytes and original exception, without assigning a producer cause. |
| Successful parse, zero frames | A measured zero-frame baseline, including visible zero-length-field writer headers. |
| Successful parse, positive frames | The exact parsed frame count/format for that captured byte snapshot. |

An implementation fallback of zero is not evidence that zero frames were
measured. Baseline observation does not qualify playback, duration, nonzero
samples, tone/channel semantics, UI rendering or retirement. Any future policy
for an unknown baseline needs separate review; **this patch retains the existing
strict rejection and legacy fallback**. No readiness waiver or later guest is
authorized by this proposal.

Remote reproduction in an isolated HOST checkout:

```sh
PYTHONPATH=tests/desktop-ux python3 -B -m unittest \
  test_audio_prefix test_strict_stop.FlowStop test_strict_stop.Admission -v
```
