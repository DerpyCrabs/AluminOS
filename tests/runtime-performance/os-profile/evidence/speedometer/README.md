# OS boundary profiling run

`run.dlUN3Vmw`, candidate `osprofile03`, completed official Speedometer 2.0:
22.98 runs/min, 480 steps, 10 iterations, 16 suites. Final guest display inspected.
This is diagnostic instrumentation, not the production performance candidate.
All Ladybird archives remain byte-identical to normal01. Only libc and the OS
entry adapter contain sampling hooks. QMP Start Test input and result are retained.
The harness unverified status remains unchanged; manual completion does not imply
an automated acceptance check. Known Inferno errors remain a comparison caveat.

Last exported counters include approximately 641 million malloc calls and
640.7 million frees, with 99 million calloc calls. Categories overlap (calloc
calls malloc), include loading/startup, and exclude unflushed worker tails.
Sample durations include clock cost; futex waits include blocking wall time.
Do not sum them or extrapolate them as exclusive CPU time.

Earlier osprofile02 run.HhPuOYTu stalled before kernel console when TLS-based
sampling was inserted into global memory primitives. It was manually stopped.
The corrected fresh run removes those pre-TLS hooks and completes. This failure
remains separate from the successful correction. Only allocation and futex
boundaries are sampled here.
