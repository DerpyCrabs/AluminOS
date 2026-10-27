# Independent surface ownership review

2026-10-27, gpt-6.1-sol (confirmed available), read-only review.
Review thread: t3-thread://v1/thread:delegated-task:command%3Amcp%3A25880b9e-22d1-49c9-ab69-dc9278ebc0e4%3Adelegate-task%3Acbebec6d-5b81-4bb3-a3b5-fd2315538a9f

No concrete architectural blocker found. Authority extension acceptable
contingent on exact ARM closure/provenance and guest verification. Reviewed
ADR0097, SurfacePool/BGRA renderer, Registry, six composition-root C exports,
surface-v1.h, NativeView branch and two derivative14 LibWeb objects.

Reviewer inspected accepted Spark1 DisplayListPlayer::execute_impl: target
flush and scope-guard removal occur before return. PaintingSurface CPU
WrapPixels destructor clears SkSurface. Temporary target/bitmap destruction
therefore ends before finish. Retained Image prevents reacquisition; one
outstanding presentation orders retirement; resize keeps allocation owners.

This is trusted cooperative CPU-only authority, not SMP/asynchronous GPU
support. Persistent wrappers are identity-only and cannot access bytes after
finish. Review ran no builds or guests and is not guest acceptance.
