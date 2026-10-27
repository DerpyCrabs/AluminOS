# ADR0088 — System-owned pinyin test engine

Status: implemented with focused Spark verification; guest integration and
independent review remain open.

GOAL M4 requires a system pinyin test engine and typing `nihao → 你好` in a native
terminal. The existing service only implements Latin/dead-acute composition.
Extend that same `Interaction`, rather than adding dictionaries or IME state to
applications. Default construction and all existing C ABI operations stay Latin.

`InputMethod::{Latin,PinyinTest}` is selected by the system focus owner using the
current session. Selection cancels old preedit, validates before mutation and
persists across focus changes. `ui/text::Editor::set_input_method` applies returned
cancellation synchronously. The shell selector is separate work; no global
shortcut or browser-only special case is introduced.

The explicitly limited test dictionary has nine spellings documented in the
service README. Lowercase letters produce bounded ASCII preedit. Space accepts;
Enter/Tab/explicit commit accept; punctuation commits then inserts literally.
Unknown spelling is preserved. Backspace edits spelling, Escape cancels. At 32
bytes, the next letter commits the old spelling and starts another preedit.
Thus the service uses at most two owned actions per key without silent loss.
This is a deterministic test engine, not a general candidate-ranking Chinese IME.

Existing focus, stale-session, selection anchoring and clipboard contracts remain
in force. The service has no document references or callbacks. No serialization,
architecture branch, new dependency, unsafe operation or FFI layout is introduced.
Allocations use the existing caller mask/allocator contract. The service does not
try to rasterize Chinese text or substitute missing font glyphs.

Tests exercise actual native editor selection replacement and system clipboard
transfer, old-session cancellation, method switching, unknown spellings, bounded
composition, punctuation and release/modifier behavior. All existing Latin tests
remain in the focused affected-crate suite. Runs occur only on Sparks; x86 is the
only freestanding target. `tests/pinyin/README.md` records exact evidence.

Remaining acceptance: system font coverage/fallback, visible shell engine choice,
physical typing in a real native terminal, and terminal↔Ladybird clipboard. The
passing host service tests must not be reported as completed M4 or guest typing.
