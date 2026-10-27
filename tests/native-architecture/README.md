# Native architecture tranche

Implemented and ARM guest-verified,2026-10-27. See ARCHITECTURE.md, ADR0096 and
ADR0097 for current contracts. This work changes subsystem ownership and
interfaces; it introduces no benchmark-specific path or algorithm optimization.

- Native callback/timer executor moved below the browser personality. Kernel
  composition uses it directly; compatibility C symbols and web ordering remain.
- Safe reusable CPU SurfacePool has exclusive write and immutable reader phases.
  Genuine ARM Ladybird paints into OS-owned BGRA allocations and transfers their
  identity directly to the retained desktop. No intermediate bitmap clone or
  pixel-format import allocation on the new path. Output composition remains.
- Existing typed owned page/mapping/aligned allocation APIs already implement the
  native bulk-memory boundary; they were reused rather than duplicated.
-8GiB diagnostic profiles now provision the existing verifier/table and native
  UI heap capacities for that RAM size and overlapping surface generations.

Focused executor, surface, launch-profile and source-policy checks pass. Actual
ARM rendering, Google form search/post-load scrolling and official Speedometer2.0
completion pass manual guest review. The benchmark reports6.458runs/minute,
10iterations/480steps, with the same30known Inferno exceptions and absent
confidence statistics. No performance improvement or clean compatibility pass
is claimed. Original JSON, images, configuration, source/artifact identities,
physical input and raw diagnostic statuses are retained under evidence/.

Failed boot/heap runs are separate. The x86 NativeView source and archives remain
pinned and unchanged. Both-target executor/scene compilation passed; a complete
x86 image remains blocked by pre-existing entry.cpp provenance drift, which was
preserved. No broad regression matrix, minor IME/clipboard work or commits.

Architectural scope is the current native browser/UI experiment. Native applications
are integrated into the OS image; there is no planned general application loader.
Recovery, SMP and a Linux application VM inside AluminOS are future work. The Linux VM on Spark3 remains a reference machine; its fixture server
was temporarily stopped to release8443 for native runs and then restored with
a fresh log directory; the VM/result remains unchanged.
Future performance work must profile and improve real subsystem implementations,
without changing benchmark semantics. That implementation work was not started.
