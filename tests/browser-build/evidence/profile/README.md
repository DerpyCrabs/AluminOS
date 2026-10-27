Bounded x86 startup profile, Spark2, 2026-10-27.

Remote `/tmp/aluminos-browser-profile.WwbaZ0WS`, invocation
`run-1793056465371467196-680336`, guest
`x86_64-browser-1793056467534110513-680336`.
Same ELF as the third diagnostic:
`3e5bb34703461bf829c5afdacc1ecf02ed441bd20bbb8d749520c524bc0692fa`.

`tests/browser-build/diagnostic/register_samples.py` adds eight read-only
`info registers` requests to the existing single QMP pump, at 60..165 seconds.
It never pauses the CPU. Raw requests and responses are retained in qmp.jsonl.
All eight samples map to validation: seven Walker::walk, one intentions.
Five Walker samples are directly in the linear manifest-search loop. These are
bounded diagnostic samples, not a statistical benchmark or proof of deadlock.
The run timed out after 180 seconds without browser acceptance.

The correction caches the last matching immutable manifest entry within each
Walker. Non-overlapping virtual ranges make a containing entry unique. Cache
misses preserve the original search; holes still reject, and every actual leaf
still undergoes descriptor, translation, effective permission and attribute
checks. Cache lifetime ends with inspection; no authority or mapping survives
commit through it. Zero unsafe changes and no public API change.

Focused evidence: missing-cache RED, cache/hole/boundary/unsorted-range GREEN,
then 15 synthetic table checks and 2 production x86 store checks passed on
Spark2. The cache test verifies one scan for 128 pages of one range. Guest
performance and rendering remain separate evidence.

The cache-only guest still timed out; its new samples identify the prospective
write-plan search in `ExtensionOverlay::read`. The second local optimization
tracks exact touched table IDs in a private `[bool; P]`. Every write sets its
membership bit; reconstructing an overlay from a saved plan derives membership
from all records. Untouched tables read the real store (or existing invalid
new-page behavior); touched tables retain the exact slot search. Addresses and
slots are still validated before either path. This neither caches actual page
contents nor omits independent whole-tree inspection.

The same 18 focused checks passed after this delta. Removing the membership
update deliberately makes the real x86 store test fail (`overlay-mutation-red.log`).
An independent source review and another bounded guest are pending.
