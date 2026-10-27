# Startup chain omitted by the original metadata-only audit

Actual failed Speedometer ELF is pinned in `elf.sha256`, from
run.k3L81PIC/run-1793098943226773187-4188575. Extended audit added browser_guest,
browser_owner and personality_threads selectors; no rebuild was needed.

`setup` has a genuine3558496-byte frame:160-byte save,0x364*4096 probed bytes,
then0xbc0 bytes. `enter` adds7344, Foreign::enter16, scheduler entry80 (separate
`scheduler-entry.txt`). Total startup frame chain3565936 leaves only628368 bytes
on4MiB before small admission helpers; setup's first current_stack_admitted
necessarily rejects the2MiB remaining guard. mapping_stack itself uses64 bytes.
This is a guard rejection consistent with pre-resource failure, not proof of an
observed stack overflow. Parent adds exact live diagnostic independently.

A bounded Google-only initial owner8MiB preserves the2MiB remaining guard and
worker4MiB policy. The same startup chain would leave4822672 bytes (~4.60MiB).
Conservatively adding the earlier measured1381744-byte metadata chain while
setup remains live totals4947680 bytes (~4.72MiB), leaving3440928 (~3.28MiB)
under8MiB. setup returns before the foreign C++ entry, so that large frame does
not remain across normal browser execution. No kernel_main/dispatcher frame is
added across a real scheduler stack switch.

These are measured finite chains, not a universal recursion guarantee or a new
compiled8MiB candidate. No production edits, builds or guests were performed
by this diagnosis. Parent owns the explicit owner-size change and fresh guest.
