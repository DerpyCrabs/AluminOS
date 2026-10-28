# Native allocation wrapper candidate

run.JovwpFe1/osallocationfast02 passes468matrixsamples,4cross-thread checks,
debug logging and allocationAPI preflight. Debug true logs actualmalloc64,
free(valid),free(nullptr), then restoresconfig. Alignment4096/262144,calloc
zeroing and realloc grow/shrink preservation pass. No odd invalid pointer is
freed: caller-address capture is established by source-derived host checks
and generated free instructions, not an undefined guest operation.

Typical32..4096byte libc pairs improve about25ns→17–18ns. Cached pool control
also shifts about10.8→14.8ns across these builds, so these are not additive
exclusive costs or a clean isolated cycle attribution. Full uninstrumented
browser measurement is required. All Ladybird archives remain byte-identical.
Object disassembly retained is from fast01, same3production changed sources;
fast02 additionally adds debug/API diagnostic preflight to the OS entry hooks.
Guest was manually stopped after PASS; no Google acceptance claimed here.
