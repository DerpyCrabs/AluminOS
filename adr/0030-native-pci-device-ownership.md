# ADR0030: Native PCI function and BAR ownership

Status: implemented finite ownership path; native guest acceptance remains with
parent. Baseline read-only PCI inventory: `9f0b575`. Date: 2026-10-26.

## Decision

`pci_device::claim(host, root, inventory, index)` consumes no numeric authority.
It checks that the genuine inventory belongs to this Host, selects its immutable
function record, and authenticates the genuine `PciRoot` against the Host's own
retained MCFG. Live identity, class/revision, header, command, subsystem and all
six original BAR words must match the inventory. Initial support is type-0
functions on the root base bus, without enabled bus mastering, ATS, PRI or PASID.
Bridges, I/O BARs, below-1MiB/reserved BAR encodings and malformed/long extended
capability chains are rejected. Firmware resources must remain the same snapshot;
there is no hotplug, `_SRS`, reassignment or concurrent firmware reconfiguration.

The permanent `BootstrapHost` retains up to 32 function claims. Acquisition is
one Host admission with no AML callbacks inside it. Existing overlapping ECAM
leases prevent acquisition; once claimed, firmware PCI opens/reads/writes and
raw memory mappings/accesses that conflict are denied, including old handles.
Unclaimed functions retain normal callback semantics. The legacy CF8/CFC port
path remains excluded by the existing unsafe Host construction contract.

BAR probing snapshots the command and all six BAR words, clears I/O decode,
memory decode and bus mastering using a **16-bit command write**, then verifies
readback. It writes all ones to each memory BAR (both words before reading a
64-bit pair), derives a power-of-two extent from the actual mask, checks encoding,
assignment, alignment and overflow, and verifies restoration of each word.
Successful sizing restores and verifies the original command. On any transaction
error cleanup attempts all saved BAR words with decode disabled; it never restores
an enabling command. A failed disable must be verified before touching BARs.
Neither fabricated sizes nor fixed device addresses are used.

Every complete BAR must fit exactly one memory `_CRS` window, including positive
translation and checked CPU extent; partial/ambiguous overlap fails. Full page
backing must fit that translated window and avoid all RAM/image/firmware/device
exclusions and ECAM. BAR extents must be mutually disjoint and conflict with no
live external lease. Mapping uses the **same Host cache, Active, Runtime and
retained page tables**, without another physical alias or mapper. The private
window parameter authorizes only this validated native claim, never arbitrary
firmware mappings.

Ownership becomes permanent before the first config mutation. Errors retain the
claim, config lease, every acquired BAR lease and all mapping backing. Failed
claims additionally deny AML access throughout their root memory windows: before
sizing succeeds the real BAR extent may be unknown. A mapping publication error
preserves the existing Host-wide poison behavior. Restoration failures are not
reported as rollback success. There is no reclaim/retry/unclaim method; dropping
or forgetting `Device` cannot return hardware to AML. Quarantine can deny other
functions under the failed root, deliberately preferring exclusion to guessed
extents.

## Driver-facing API

`Device::root()` and `address()` return evidence, never authority. `config_read`
allows fresh capability inspection under the claim; `dma_preflight` checks the
retained healthy owner and disabled busmaster/ATS/PRI/PASID state. It is not DMA
admission, device reset proof or proof of completed requests.

`enable_memory(&self)` clears I/O decode and busmaster, sets only memory decode,
and verifies readback; failure quarantines the claim. No API enables bus mastering.
`bar(&self, index)` borrows a bounded `Bar`. A Host-owned bit ledger allows one
live top-level handle for each disjoint BAR; duplicate borrows fail. Dropping the
handle releases only this borrow, not any resource. Forgetting it retains the bit.
`subregion(&mut self, offset, length)` exclusively borrows its parent, preventing
use of the parent while a child is live. No pointer, mutable reference or numeric
claim token escapes. Handles are not Send/Sync, Clone or Copy. This shared Device
borrow lets a DMA Domain retain the authentic requester while the driver accesses
exclusive register handles.

MMIO read/write8/16/32/64 check overflow, extent and natural alignment, require
memory decode enabled, and run through Host admission. They reuse the accepted
Host volatile accesses and `Barrier::acquire`, `publish`, `complete` on both ARM
and x86. No new ordering implementation or architecture code is introduced.

## Unsafe ceiling and caller obligations

All existing `BootstrapHost::new` invariants remain: sole permanent bootstrap CPU,
no migration/SMP/ISR or fault-path Host calls, no external owner/mapper aliases,
complete physical RAM and resource exclusions, retained Active/Runtime/heap,
exclusive VA aperture, correct cache/device memory attributes and complete
firmware lifetime. Installed Host and genuine root/inventory must come from that
same unchanged interpreter/platform session. External SMM/hypervisor/device
replacement and asynchronous firmware resource mutation are outside this model.
PCI config and allowed BAR accesses must be supported by the physical platform;
CPU bus faults are not recoverable `Result` failures. No recovery claim is made
for power loss, machine check or hardware violating PCI configuration semantics.

The driver must revalidate capabilities using the fresh exclusive config view,
validate every capability subextent against its sized BAR, choose register widths
and side effects supported by the device specification, reset/negotiate the
actual device, and separately acquire reviewed DMA/interrupt authority. Memory
decode is not DMA permission. Initial off busmaster is required; this path cannot
quiesce an already-running DMA function. Later DMA enablement and completion/reset
proof require the concrete driver; no generic completion boolean is accepted.
The parent must retain inventory through claim, select the matching genuine root,
and wire the real virtio input/net device path. No guest input/runtime result is
claimed by this ownership-only change.

## Verification

Only isolated Spark3 directory `/tmp/aluminos-pci-device-VYvrcD3y`, maximum eight
jobs. Red: architecture test failed because production `pci_device.rs` did not
exist. Green tests exercise production transaction, bounds/translation and claim
policy with read/write/ignored-write fault injection, 64-bit pairs, unassigned and
malformed BARs, duplicate/partial windows, retained quarantine and duplicate BAR
borrows. Existing architecture tests also run. Temporary remote-only binaries
compile and link the actual kernel Host, mapping/Runtime owners and all public
Device/Bar APIs for aarch64-unknown-none and x86_64-unknown-none, with rebuilt
core/alloc and the real platform linker scripts. A retained fixture function is
linked into each ELF; no mocked native owner stands in for either architecture.
No local build/test, QEMU, Spark1, commit or additional agent was used.

## B1 correction: uncertain cleanup revokes existing owners

The independent source audit found that root-window quarantine blocked future
requests but did not revoke an already-issued healthy Device/Bar under that root.
Both outer failed-claim cleanup and failed memory-enable cleanup now use the same
checked command-disable operation. A failed write, failed read, or mismatched
readback permanently poisons Host admission. Every subsequent operation,
including accesses through previously issued handles, stops at that shared gate.
No claim, lease, borrow bit or mapping backing is removed. Successful verified
disable may leave unrelated healthy owners usable, but never clears prior poison.
A BAR restoration failure can continue only when final decode/busmaster disable
is verified; the failed function remains permanently quarantined and unavailable.

Focused Spark3 red-green test retains A's healthy claim and live BAR borrow before
B cleanup, then injects write failure, read failure and silently ignored disable.
The prior discarded-result behavior failed the write-failure case; the corrected
shared admission rejects all three uncertain outcomes, while verified cleanup
preserves admission and all cases retain A's resources. Both real native compile
fixtures are checked again. Unsafe counts are unchanged.

## Actual-device denial diagnosis (2026-10-26, focused derivatives)

**Still blocked; no successful claim, reset or DMA-buffer guest acceptance.**
The original ARM `device.pCYI8cYN` and x86 `device.xFf11YiA` failed logs are
preserved. No policy gate, BAR transaction, B1 cleanup, busmaster API, scheduler,
input adapter or parent wiring was changed in this diagnosis.

The retained implementation adds `ClaimStage` and `claim_diagnosed`, sharing the
same transaction with the existing `claim` API. Smoke failure reports the last
claim stage and original HostError. After live identity/command/BAR authentication,
`BusMasterEnabled` identifies an inventory command with bit 2 set; the existing
`dma_off` check still performs its live read and rejects it. These labels are
only diagnostics, not capabilities or additional admission paths.

ARM initial diagnostic derivative `spark-3/device-focused.aHo3hzv1` reports
`Claim { stage: "dma-off", source: Denied, command: 6, ... }`: live identity,
command and BAR equality passed, but the initial command is **0x0006**, including
busmaster. Final compact diagnostic derivative `spark-3/device-focused.Ekgnz1tU`
reports `Claim { stage: BusMasterEnabled, source: Denied }`, followed by TEST FAIL.
Its run is `run-1793038527894487658-1749955`, guest
`aarch64-display-1793038539960296896-1749955`. Exit 0 is QEMU's ARM shutdown code,
**not a passing verdict**: checked scanout and acknowledged host quit are absent.

X86 diagnostic derivatives `spark-2/device-focused.vuNKmhDs`,
`device-focused.x6wnEYb0` and final `device-focused.1EljqfED` all fail with exit
35, no timeout, no checked scanout or acknowledged quit. Serial stops after
`LAUNCH contract=verified`; these do **not** establish the x86 denial stage or
command. The final run is `run-1793038526902295234-1360819`, guest
`x86_64-display-1793038538711707225-1360819`. Reducing the error payload, then
replacing string stages with a compact enum, did not recover its failure line.
The original x86 log's Native(Denied) remains valid evidence; equating its cause
to ARM would be speculation. The missing diagnostic output remains unresolved.

Local evidence is under `target/remote-evidence/` at the paths above. Remote
workspaces with the same names retain exact source, build and image provenance.
Each derivative starts from the original failed run's immutable `source/`, not
the current workspace. Only `kernel/src/acpi_host.rs`, `pci_device.rs` and
`device_smoke.rs` are projected. `BASE-MANIFEST.json` identifies the retained
base; each run's source manifest identifies exact final bytes. `PROJECTION.txt`
records one harness-only change: `xtask test` skips broad host checks already
run by the parent. Consequently its `host-result.txt` Ok means **skipped**, not
a fresh host-suite pass. All actual display guest checks remain unchanged.
No scheduler/context/input-device sources appear in these manifests. Runs use
Spark3/ARM and Spark2/x86 only, CARGO_BUILD_JOBS=8 and the existing 120s timeout.
No local build, Spark1, broad-suite repeat, additional agent or commit occurred.

The confirmed ARM failure is the documented initial-state restriction, not a
confirmed BAR/admission implementation defect. No defect red/green is claimed
and the existing PCI transaction fixtures remain unchanged. Clearing busmaster
alone supplies no proof that old DMA transactions have drained. Parent-owned
firmware handoff/device quiescence policy must resolve that precondition before
claim/reset and admitted buffer proof, and before the next input guest. Do not
merge the proposed adapter busmaster API as a workaround for this initial gate.

Exact unsafe counts remain Host **34/34**, PCI device **0/0**, smoke **1/1**,
PCI-device fixtures **0/0**, counted with the repository's comment/string masker.
The accepted B1 correction and audit r2 are retained without modification.

### Corrected x86 observation

The later independent audit `audits/2026-10-26-x86-device-serial-diagnosis.md`
checked the actual retained `device-focused.1EljqfED` bytes: both remote and local
serial logs contain `BusMasterEnabled`, `Denied`, and `TEST FAIL`. The missing
serial statement above is withdrawn for this final derivative. One exact-input
TCG diagnostic confirms ordinary board failure exit 35, with no CPU exception.
Thus x86 independently proves the initial busmaster-enabled admission blocker;
its full command value is not inferred from ARM. No serial or stack fix is
justified by this evidence. Further implementation and tests are x86-only per
the latest user direction.
