# Controlled CPU5 Linux reference

Actual unchanged Linux Ladybird binary/source/resource build in the existing ARM
Linux VM: one vCPU,8GiB, Spark3 KVM. All QEMU threads pinned CPU5 before physical
QMP Start; recorded affinity and original capture/results retained. Native guest
was not running during this benchmark. Genuine Speedometer2.0 completes29.67,
all480steps/10iterations/16suites, viewport960x668,DPR1, empty confidence field.
Final result rendered and inspected; original read-only post-completion observation
is in guest/speedometer-result.json. No callbacks/timing/results were changed.
The browser journal contains the same30known Inferno exceptions as native.
Historical unpinned30.49 remains the objective, not replaced by this result.

Initial display was DPMS-off; physical pointer motion restored visible content
(ready-active.ppm). Deleting the preceding WebDriver session caused an upstream
TRAP; failure log remains in guest/. Same installed binaries/unit were restarted,
new session0dc0c401-4e8b-4e2d-91c7-35a3553b59f0 and journal unit invocation
fee283db9c28415691472d4a5acc5690 identify the completed run. Browser source was
not patched. HTTPS fixture queued-server implementation and workload unchanged.

This controls CPU placement, not the full build. Linux's later-march=native
flag overrides-armv8-a and it uses libstdc++; native uses ARMv8-A and libc++19.
Do not attribute the whole observed gap to the kernel. After-result smaps shows
4KiB pages and zero huge mappings in both WebContent processes, THP=madvise.
