# Read-only input device diagnosis

Same queued-delivery ELF `c644eab32248a63a74af6cc030e1041c08843eb229130216df48be8b1996bad9`.
Spark2 runner `/tmp/aluminos-browser-input-device-guest-01`; retained invocation
`run-1793063979951954987-2070940`. The run remains a failed timeout.

The actual QMP responses show both virtio input devices ready, started, not
broken or disabled, and the virtio tablet selected as the current pointer.
Keyboard event-queue used index advances from 12 to 40, tablet used index is 7;
available shadow indices stay 64. This demonstrates host delivery, not guest
consumption or frontend handling.

Both CPU observations show RIP `ffffffff80001861`, HLT=1, IF=0 and unchanged
registers. `fatal-symbol.log` independently identifies that address in the exact
ELF as the `aluminos_x86_fatal` halt loop. CR2 is `fffffffffffea828`, but the
exception vector and faulting instruction still require the saved hardware
frame; CR2 alone could be stale. The stack read is the next diagnostic.

This supersedes the tentative idle-pump diagnosis as the immediate runtime
blocker. The polling placement correction remains source-reviewed but does not
prove resolution of this fault. No guest acceptance.
