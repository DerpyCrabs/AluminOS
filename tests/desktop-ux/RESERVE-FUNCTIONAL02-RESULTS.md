# Standalone reserve functional01: unqualified

The separately released, exact [prepared plan02](RESERVE-FUNCTIONAL02-PREPARED.md)
ran **once** on Spark1. Six stages passed; the audio helper stopped before audio
open, and the four remaining stages were blocked without invocation. The whole
gate is **false**, despite wrapper exit zero. There was no rescue, retry, second
guest, source/input repair, build, or policy change.

| Required stage | Actual outcome |
| --- | --- |
| Initial Library, second launcher, browse, geometry | Passed unchanged interaction/render gates. |
| PNG open/rotate/original-size/close/reopen | Passed; actual four-quadrant frames inspected. |
| Text display/edit/save/close | Passed; original line and appended `ux saved` visibly inspected; actual file became the exact 38 expected bytes. |
| Audio | Terminal helper failure before opening the file: `ValueError: not PCM WAV`, `where=audio-prefix`. No audio guest request or playback acceptance. |
| Clipboard, controlled browser, Google, workflow cleanup | Blocked, `invoked=false`; no acceptance for these stages. |
| Owned-process teardown | Existing-peer diagnostic once, QMP quit ACK, QEMU exit0 without forced termination, owned backend/gateway gone. This does not replace native workflow cleanup. |

The failure came from the strict audio-prefix guard before `open_file`, not an
observed playback failure. Its exact earlier live bytes were not retained.
After quit, the retained WAV is a valid empty 44-byte stereo PCM44100/16-bit
header with zero frames (SHA
`991cd2a53281fab26a26b23f2b3d7a020e277b83978ea36796679e0952ae7575`).
Those final bytes cannot prove the earlier prefix or its producer cause. The
previous Google close/retirement defect remains open and was **not reached**;
this run supplies no comparison or equivalence claim for it.

## Exact case and retained evidence

Remote base is
`spark-1:/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
The raw guest case is **`target/rf02h/target/r/`**. Authorization, immediate gates,
exact command, terminal record and read-only replay are under
**`target/reserve-functional-guest01/`**. Full PPMs, QMP, serial, HTTP, actions,
WAV, process and cleanup receipts remain retained. Derived captures/reports
are in `review01/`; only concise documentation is committed.

HOST943/rf02h manifest0a86, GUEST678/116, kernel d7, linked native2cc/candidate099,
descriptor5b4/closure9f and legacy1CPU/8GiB/1920 remain the exact reviewed inputs.
The final admission was
`92021cd2121cfcc5cc8a93db7c0e9bb971c7e48bbd57d11e2f88a9609539fd8e`;
canonical argv hash was
`4684497497423a54d4273c8bdd4d7bed7d1aa9417e1709586853ab1fb94b23c3`.
Absolute fixture verification, fresh state, certificates/key/CA/nonce,
source/all8895 admission pins, runtime/tools, image delta and ports18444/32500
passed immediately before children. No certificate or pin changed.

| Receipt | SHA-256 |
| --- | --- |
| `exclusive-authorization-claim.json` | `f232dcc97f3c75f9dea73107dc95d68aed67571c66b5d2e9ffe777af92d67104` |
| immediate `preflight.json` | `b57a3a8c4ded119abbcb49520cabf997726eff49cc3a85df5ae6a62466af5e4f` |
| guest `result.json` | `b2c0c2216599474adb9759a9d4ccd82b912b4014bed98b8424839af7927f0a53` |
| guest `strict-stop.json` | `caab38d04ac9c712d4d49f1b21d9fd29f84dfdb9bf8f50d1c4a05437c183004d` |
| `review01/outcome.json` | `ffa5bd6e825829cafdc279e3577d7d6dab5d4b4d8c7e5b2759c86ca4f10a6fcd` |
| `review01/manual-rendered-review.json` | `b17ee6eb7cb3078aec818f6e7f179036bacb9ec8b2018774c810e3ad0bdd4ecb` |
| `review01/checkpoint-pins.json` | `bad1ceb615090df86e71a0aabf9de8b0f3d3e18561642fe1286090027e1a5947` |
| `postrun-source.json` | `509471705ddcc4c243a02eee07593088d3d0b3affbb839ecb3090cae846b79c9` |

Replay compares HOST monotonic QMP sends to the first error's HOST monotonic
boundary: **zero further physical input**, all four remaining required stages
blocked/uninvoked, exactly one diagnostic before quit (1,170,913ns, within the
existing three-second bound), original error retained, no diagnostic/teardown
errors, owned processes gone, whole-gate false. Its 17 recorded checks passed;
their scope is this stop/cleanup path and partial outcomes, not ALL11 acceptance.
Nine exact full-RGB PPM-to-PNG conversions were visually inspected, including
initial/moved Library, all PNG transitions, original/saved text and final
Library. No image content was cropped, resized, or generated.

Read-only replay script is archived as `analyze.py`, SHA
`62a1b13ba7374bda335683153a7d5a4979667ef505f3fef8b1225d15f33b75f7`.
It consumes raw evidence and writes a fresh review directory; preserve existing
`review01` when adapting its output for an independent replay. The postterminal
source verification is recorded separately in `postrun-source.json`.

The writable fixture is now consumed: intentional saved text/backend state
means its initial receipt is not reusable launch admission. Immutable HOST and
guest inputs remain preserved. No unchanged passing unit controls were rerun.
There is no memory, performance, default-promotion or Linux comparison claim.
