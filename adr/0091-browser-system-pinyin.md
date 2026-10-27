# ADR0091: System mode selection through the browser Interaction ABI

Status: implemented; verification in tests/browser-pinyin/README.md.

The existing six-function Interaction C ABI remains unchanged. Its key adapter
reserves Ctrl+Space on the authenticated current session, selects the system
Latin/PinyinTest engine, and suppresses duplicate/repeated Space downs. Release
state is tracked independently of Control, and focus acquisition resets the
held-key latch. Stale sessions cannot mutate the latch or service mode.

The chord emits an idempotent Cancel even when no composition exists. This is
required by the actual C++ consumer: it forwards empty Control batches to page
shortcuts. Cancel clears only transient composition, never document contents.
All native allocations and release paths retain the existing mask and ownership
contracts. No ABI layout, export count, unsafe site or C++ archive changes.

The genuine browser sequence adds physical Ctrl+Space, nihao, a retained preedit
capture, Escape, and Ctrl+Space back to Latin. It preserves the previous rejected
input, acute composition, clipboard and real resize/restoration checks. It now
requires 66 acknowledgments and seven capture barriers. The pinyin capture must
have a full-length native underline; the short acute capture cannot substitute.
The original HTTPS, 300-second clock, process and acknowledged-quit requirements
remain unchanged.

The C-ABI test exercises actual owned Chinese commit edits, but this guest phase
intentionally cancels preedit: current browser Skia resource fonts lack verified
CJK coverage. Native system CJK rendering is independently implemented in
ADR0089/0090. Chinese DOM glyph rendering, URL-bar integration and terminal/browser
clipboard remain separate completion requirements. This change is not completion
of the original IME or desktop goal.

## First guest findings and correction

`run.17pGIjhv` remains a failure (290-second timeout, 54 commands acknowledged).
Visual inspection also found that the underline-only pinyin barrier could accept
`nih` before the full snapshot. The kernel now emits a finite test observation
only when the authentic focused/composing snapshot is exactly nihao and its native
frame has been presented successfully. QMP waits for that complete line before
requesting the pinyin capture. Partial, queued and unterminated records reject.

Inspection found unconditional shell redraw/upload for key-only device batches,
although Desktop ignores key events. Those uploads are skipped. Pointer, focus,
resize and loss reports retain shell redraws; genuine C++ frame callbacks and
native preedit changes still render/upload normally. A real Desktop frame test
proves byte-identical output across key-only routing and preserves both commands.
No timeout, clock bound or image requirement was increased.

The second run (`run.2LgPkfeC`) produced and visually confirmed full nihao, but
still timed out at 54 ACKs. It is not accepted. Input delivery now drains at most
eight ordered synchronous commands in one reserved owner callback, stopping on
BUSY/error and retaining that command. Every foreign call remains outside all
native borrows/masks. Completed/rejected commands retire exactly once; nested
polling cannot schedule another delivery until the capture retires. The frontend
snapshot is refreshed once after the bounded drain, coalescing transient display
updates while preserving every DOM/key operation. Nine focused routing tests
cover this ordering, bounds, BUSY/error retention and rejected-command progress.

Final x86 run `run.WV2xCSFs` passes the unchanged demo deadline and full pipeline:
66 ACKs, seven visually inspected captures, HTTPS/clock and clean teardown.
Complete-evidence duration is 263.419273121 seconds. All changed inputs match the
frozen source manifest. Earlier failures are retained independently. This grants
only the finite composition/cancellation path; the completion limits above remain.
