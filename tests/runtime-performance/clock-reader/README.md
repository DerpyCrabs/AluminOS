# Read-only clock and foreground admission experiment

ADR0110 documents the implementation and ownership contract. The current working
tree retains this general clock-service improvement; it is **not a proven browser
speedup**.
Source files before the change are retained as .txt in baseline/; code-change.patch
isolates this work from the pre-existing dirty tree. source-hashes.json binds both
versions. Do not use git reset/checkout to remove unrelated work.

Focused tests5pass; source policy passes after architecture selection was moved
out of shared Host into an optional architecture capability. x86 threads compile
passes. Earlier aggregate-harness/lock setup/policy failures remain in host01.
Native01/02 verify clock probes and Google interaction but reach their original
120-second deadlines. Native03 verifies the final clock path at30.11ns/call and
stops after PASS with identity evidence. No deadline was increased.

Allocator-only Speedometer confirms29.60 after29.43. Corrected combined clock
experiment speedometer02 completes29.25 with all480steps and inspected final
output. Linux30.49 remains unmet. The same30 known Inferno errors remain.
Speedometer-aborted01 was stopped before Start for the source-policy correction;
there is no result from that attempt. All74 engine/dependency archives unchanged.

The lower clock-call cost and removal of the shared-State borrow justify retaining
the subsystem change independently of Speedometer, as explicitly requested.
Investigate workload-phase costs and the synchronous regression separately;
whole-window clock sampling includes unscored polling. Isolated ISA trials use
the pre-clock baseline only to avoid mixing variables.
