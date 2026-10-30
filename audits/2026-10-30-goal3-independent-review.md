# Scoped Goal 3 independent review

Reviewer: independent read-only agent `/root/goal3_independent_review`, explicitly
requested and authorized by the user. Reviewed the implemented Goal 3 diff and
ADRs 0121/0122. This record is written by the parent from the reviewer report.

## Findings and resolution

- ARCH-G3-001 (P2): virtio-gpu rejected padded Frames/Images accepted by ramfb;
  common conformance tested only packed Images. Parent added counted packing
  adapters and common coverage for Frames, RGBA/BGRA, strides 8/12/13, cropped
  spans, and partial/empty/invalid damage. This also fixed ramfb's BGRA Frame
  rejection. The added test failed before the fix and the full display/virtio
  package tests passed after it on spark-3, nightly-2026-10-26, four jobs.
  Evidence: `tests/virtio-gpu/evidence/padded-display-{red,green}.log`.
- Canonical ARCHITECTURE rendering and I4 rows were stale. Parent reconciled
  them with direct browser scanout and the two-display conformance suite.
- I12 is unproven: final native wheel medians 13.024 and 14.316 ms overlap and
  sometimes exceed preserved Linux medians. No new implementation defect was
  alleged, and this review does not establish latency parity.

The reviewer found no new blocking lifetime/fence/IRQ/wakeup defect in its
 targeted inspection. ADR0121 ownership/fences were acceptable within scope,
subject to the conformance fix; no blocking source defect was identified in
ADR0122. Parent fixes have not received another independent review.

## Architecture checklist and limits

The review examined GOAL §6: hardware-only virtio protocols, no new native
fd/errno/ioctl or daemon boundary, retained Images, board admission, counted
fallback copies, quarantined failed owners, bounded unsafe scope, existing
X86-SMP-DEFERRED expiry, diagnostic-only fixture controls, typed hardware queues,
and distinct Image-reader/DMA/host-resource lifetimes. Desktop still uses a
concrete CpuRenderer requiring backend integration; arbitrary-board support and
general restart were not demonstrated.

Coverage was targeted source/diff/test inspection. The reviewer performed no
new compilation, benchmark or remote UI run, did not replay every capture/hash,
and did not sample ten random files or reconstruct per-file edit frequency.
This is a scoped Goal 3 review, not full milestone audit certification. Neither
ADR review establishes Google interaction or I12 acceptance.
