# ARM owned virtual views

Production ARM now exposes the same affine `OwnedMapping` and Runtime
map/protect/unmap interfaces as x86. Reservations include absent guard pages;
only completed unmap plus actual-root inspection returns Pages and retires VA.
The permanent internal RW/NX HHDM alias is retained without exposing a slice.
Dropped/failed mappings quarantine backing. No executable mapping is supported.

ARM changes use break-before-make: validate the complete old descriptor set,
clear it, `DSB ISHST; TLBI VMALLE1IS; DSB ISH; ISB`, then publish nonzero
replacements and complete maintenance again. Error paths also complete
invalidation. HA/HD remain disabled by the existing validated entry contract.
Both actual TTBR roots and controls are checked and the entire tree inspected.
This follows the translation-table maintenance rules described in
[Arm memory management](https://developer.arm.com/documentation/102105/latest/).
The numeric reservation helper mirrors the working x86 helper; it grants no
physical memory authority. Legacy extensions cannot occupy the owned VA window.

## Executed evidence

All execution was on Spark3, max eight jobs, nightly-2026-10-26. No local tests,
x86 guests or ARM browser runs were performed.

```
scripts/remote.sh run --target aarch64 --case pass
```

Exit **0**, retained checkout `spark-3:/home/crab/Projects/AluminOS-runs/run.KzWg4ioc`,
invocation `run-1793080793378485336-848644`, guest
`aarch64-pass-1793080806109295560-848644`. QMP RESUME to guest SHUTDOWN:
**6.443105 seconds**. Host suites were explicitly skipped by the focused command.
The serial record `OWNED-VIEWS guarded/ro/rw/unmap/reuse=ok` follows real guarded
three-page allocation, RO volatile reads, RW volatile write, unmap/backing-byte
check, identical-address remap and final unmap. Existing runtime/timer/ACPI/PCI
verifiers and the normal pass classifier succeed. The direct smoke is now shared
with x86, but its new invocation has not been executed there.

`evidence/run.log`, serial/QMP and image records preserve the run. Full immutable
sources, build and ELF remain in the retained remote invocation. The linked
`change_owned` disassembly is retained here. Its frame is 0x354b0 bytes, publication
closure 0x2840, smoke 0x1d0; main retains 0x23db0. These are not the complete call
chain; retain the existing **1 MiB bootstrap stack**, not a small worker stack.

A subsequent ARM `test-memory-capacity` release build passes in the disposable
`arm-owned-port` checkout. It required exposing the already-existing FrameOwner
module in rejection images so the architecture's typed owner methods resolve;
no frame allocation or activation is added to rejection execution. That single
cfg removal in main and an updated unsafe-count comment in ARM memory are the
only runtime-source differences from the passed guest;
`guest-source-identities.json` records both identities. No guest rerun was needed
for this unchanged normal-image behavior.

## Remaining gates

Exact proposed unsafe counts are in `evidence/unsafe-counts.txt`: memory 14,
runtime 17, new mapping owner 8, numeric ranges 0, shared smoke 3, main 34.
Independent source review and policy registration remain pending; no policy-pass
claim. Existing budgets were not silently raised. Hardware guard/RO fault probes,
large browser working sets and ARM browser startup are not proved by this smoke.
This port clears an implementation dependency, not the complete goal.
