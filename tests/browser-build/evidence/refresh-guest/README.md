X86 refresh-timer guest, Spark2, 2026-10-27.
Runner /tmp/aluminos-browser-refresh-guest-01.
ELF 7661f4edb12afbd1abb4d59f2987d5f04687c4aba16c1961e92c88901e51a276.
Exact image and kernel/archive deltas are retained in diagnostic-linked-input.

The 16ms upstream paint-refresh cadence is active. Actual response callbacks
again receive HTTP 200, 2002 bytes, finish=0, followed by BROWSER fatal / TEST FAIL.
The board exits before the timed screenshot. This is an explicit failure, not
rendering acceptance. The preceding visibility-only run remains preserved.

Next narrow diagnostic tags fatal domains (libc exports, thread exports, native
services, native threads, browser owner) and prints actual require errors/call
locations. It uses the existing sole console without entering Host, scheduling,
or allocating in a poisoned-state fatal path. No ownership/admission check is
relaxed, and the genuine callbacks/deadlines remain unchanged.
