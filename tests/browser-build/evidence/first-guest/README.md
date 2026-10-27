First actual x86 browser diagnostic, Spark2, 2026-10-27.

Remote `/tmp/aluminos-browser-first.wTU5BBZY`, invocation
`run-1793055629765677739-516695`, guest
`x86_64-browser-1793055632050764931-516695`.

Reused exact linked ELF SHA256
`ffe1c2832f608dc41124deb8bb7749e774406eb3b3b845d521b5b5db563b6db6`.
Original kernel source provenance is retained in the remote
`diagnostic-linked-input/` and `tests/browser-link-layout/evidence/`.
The guest source-manifest here describes the **diagnostic host snapshot**, not
an independently rebuilt kernel. `tests/browser-build/diagnostic/prepare.py`
records the host-only changes: no repeated kernel build/host suites, one timed
diagnostic screenshot, unconditional browser acceptance error retained.

Actual result: exit 35, `CXX ELF failure=Callbacks`, before activation.
No screenshot, HTTPS browser request, or browser acceptance.
The linked init array contains 2,024 entries, exceeding the old limit 256.
The real-file parser test fails before raising the finite bound to 2,048,
then passes with oversized-array rejection still asserted. No callbacks are
executed by that host test. The corrected guest remains a separate experiment.

VARS, private HTTPS key and duplicate QEMU/ROM/firmware binaries are excluded
from this local copy. Their hashes/full evidence remain on the runner.
