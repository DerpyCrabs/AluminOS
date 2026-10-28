# Current owned-block CPU profile

Spark3 run.4g8Efik4, osruntime09, CPU5, one vCPU, 8GiB. All 74 genuine
Ladybird/dependency archives unchanged. This is a profiled diagnostic run, not
a replacement for the unprofiled 28.42 result. Actual final guest display was
inspected: 28.45, ten iterations, sixteen suites and 480 measured steps.
Official source/configuration, HTTPS requests, QMP input and result are in result/.

38,645 guest cycle samples, zero unresolved addresses. now_ns accounts for
46.02% of sampled cycles, including unscored benchmark polling/waits; it must
not be interpreted as 46% of scored work. mi_malloc is 3.708%, memcpy 2.182%
and mi_free 0.922%. Within mi_malloc, 83.9% of sampled weight is on the
instruction immediately after the next-free-pointer load. Sampling skid means
this is a locality hypothesis, not proof of a particular hardware stall.
TLS access is not the dominant sampled allocator instruction.

Exact linked disassembly and weighted instruction locations are retained.
Next isolated experiment: owner-only prefetch of the next free block, judged
against the general allocation matrix before any benchmark/default adoption.
No engine modifications or frame pacing changes follow from this profile.
