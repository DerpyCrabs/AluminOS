# Live audio baseline correction

The existing audio action now distinguishes `KnownPCM` (a measured frame count,
including zero) from `Unknown` (absent/empty/incomplete/rejected pre-play bytes).
Unknown is recorded with `frames: null`, never a fabricated measured zero.
Unexpected parser exceptions and I/O/evidence failures still stop the action.
This corrects the premature pre-play header failure; it adds no product mode,
selector, CLI/environment option or new Flow API.

Qualification requires subsequent valid stereo S16/44100Hz PCM. Known baselines
require matching format and unchanged old payload; only appended payload is
credited. Unknown baselines use a conservative, frame-aligned raw-byte extent
fence, without assigning a frame count. Header repair or finalization alone
provides no new PCM. Capture shrinkage, payload replacement and format mismatch
are terminal contract errors.

The unchanged >=3.9s progress gate and complete four-second440Hz/opposite-channel
`audio_oracle.check_wave` run on newly observed payload only. Fresh native begin/
complete retirement is required using the existing complete-source frame window,
480-frame alignment and exact nonzero count; stale native receipts cannot pass.
The existing fresh file request, native body/overlay rendering and close checks
remain mandatory. Action errors still latch strict stop and prohibit later
physical input; no malformed or silent playback is accepted as Unknown.
An arrived native END with invalid retirement counters is immediately terminal;
missing not-yet-arrived native evidence remains bounded pending.

This also fixes a demonstrated false positive: predecessor ce056444 accepted
four seconds of old tone plus four seconds of newly appended silence, because
it qualified the entire eight-second file. The exact predecessor production
method, same snapshot/parser/waveform oracle and same synthetic regression
returned `passed`, frames352800/audible155680. Fixed production Flow rejects it.
Old payload is never credited to the new action.

Spark1 artifacts:
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/audio-baseline-fix01/`.
`green01.log` passed39 controls (11 new production audio/wait/stage tests,
18 exact-snapshot controls and10 strict Flow controls). The added native-counter
case passed in `green03.log`, giving40 distinct passing controls. `red02.log`
retains the expected predecessor regression failure; `green04.log` is its
focused fixed-source counterpart. The predecessor's incorrectly accepted WAV
is retained as `red02-qualified.wav`. `green02.log` preserves a standalone-copy
import setup failure; `red01` preserves an extraction-harness namespace collision.
Both were corrected only in isolated test setup, with raw records retained.

Tests execute production Flow/audio/wait/stage, the real waveform oracle and
synthetic PCM/native receipts with mocked physical boundaries. They cover
Unknown→valid positive PCM, still missing/invalid/no-frame output, preexisting
payload and header repair, format/payload mismatch, parser exceptions, stale/
incomplete native retirement, rendering failure and strict no-late-input. No
actual device, service, guest, build or fresh runtime fixture was used.

The source-only work rebased cleanly onto ce056444; prior equivalent commits
were skipped. All frozen sources, consumed rf02 data and failures remain intact
and unqualified. This is a tested correctness fix, not a runtime/media/memory/
performance qualification. Parent coordinates any actual regression guest;
allocator and idle failures remain separate open work.
