# Native ACPI integration runtime record

Parent record, not independent acceptance. Date: 2026-10-26.

Both first display invocations failed truthfully after completing the original
boot/memory/filesystem/restart checks, timer initialization and new Runtime guard
probe. No screenshot/desktop/namespace acceptance is claimed from these runs.

| Target | Runner checkout | Invocation | Case |
| --- | --- | --- | --- |
| aarch64/KVM | spark-3 `acpi.BowI6k7J` | `run-1793032991288270677-658180` | `aarch64-display-1793033003177481472-658180` |
| x86-64/TCG | spark-2 `acpi.RMsdnoWl` | `run-1793032992153436748-283725` | `x86_64-display-1793033003617839134-283725` |

Checkouts are under `/home/crab/Projects/AluminOS-runs/`; logs under
`target/xtask/logs/<invocation>/<case>`. Local mirrors are
`target/remote-evidence/<runner>/<checkout>/logs/...`. Both aggregate host checks
and policy check passed. Per-case immutable source manifests, image/firmware/QEMU
identities, serial, QMP and result files remain retained.

Both serial logs report Runtime baseline 2, masked count 2, deliveries 3 and 4,
two verified RAM aliases and unchanged roots; masked observation exceeds 20 ms.
Both report actual display publication (ARM WB, x86 WC), then
`ACPI runtime failure=Firmware(Uacpi(6))` and `TEST FAIL`. ARM exits through actual
guest-shutdown; x86 exits 35. Harness correctly rejects both as display failures.
The x86 FACS claim authenticates physical page `0x1fbdd000`, length `0x1000`,
FACS at the same address. No FACS/immutable-table overlap rejection occurred.

A diagnostic-only ARM derivative distinguishes initialization from extraction:
`spark-3:acpi.27djO4UV`, invocation `run-1793033166334196864-692789`, case
`aarch64-display-1793033178769204912-692789`. It reports
`Roots(Uacpi(6))`: real namespace initialization succeeded, PCI-root extraction
returned NOT_FOUND. No fallback or error suppression was introduced.

The local wrapper for that derivative was edited while its shell was still
reading it to add an unrelated in-progress PCI-source exclusion. This changed
its read offsets and caused a local `$2: unbound variable` after the completed
remote failure. That wrapper error is separate from the real guest failure;
missing evidence synchronization was completed explicitly with rsync. The
original wrapper/session failure is preserved. Future running wrappers must not
be edited in place. No guest was rerun to conceal this host-side mistake.

Next: identify and fix the concrete root-extraction failure, retain focused
red/green evidence, then obtain complete successful outcomes on both targets.

Further focused ARM diagnostics retain unchanged behavior:

- `acpi.fbSVl8TQ` / `run-1793033631432037719-781092` /
  `aarch64-display-1793033642888242716-781092`: stage `Crs`, node `PCI0`,
  NOT_FOUND. The typed error adds observability without changing status handling.
- `acpi.SjGSMgTJ` / `run-1793033937391926650-842455` /
  `aarch64-display-1793033948799781554-842455`: the newly retained uACPI log reports
  DSDT load aborted out of memory at `VarPackageOp`, offset 4284/5160. Upstream
  namespace loading had returned success despite this individual table failure.
  The parent still refuses success without actual root resources/ECAM reads.
  This derivative also records the mock-host logging fixture budget mismatch
  (25 observed versus 24 registered); correcting that test-only ceiling does not
  retroactively make this failed aggregate pass.

The next correction must address the actual allocation failure, not synthesize
missing `_CRS` or suppress NOT_FOUND. No root-extraction fix is yet claimed.

The final allocation diagnostic isolates the cause, without another speculative
capacity change: ARM `acpi.pzwaf2gQ`, invocation
`run-1793034143846704058-885146`, case
`aarch64-display-1793034155912558114-885146` reports `LedgerCapacity`, 32 requested
bytes, 2048 live allocations and 2048 ledger slots. Actual heap use is only
227168 of 8388608 bytes. Aggregate host/policy checks passed; guest still failed.
The allocator has space; the fixed ownership ledger is the blocking limit.

## Corrected outcomes

The fixed 2048-entry ledger was replaced by owned fallible metadata growth.
Reservation and client allocation remain IRQ-masked, exact pointer/size release
is checked, and no ISR or reentrant allocator use was introduced. The regression
failed at 2048 before the change and passed with 4097 live records afterward;
metadata reservation failure preserves live ownership. Host unsafe ceiling drops
from 33 to 29 because the raw constructor ledger allocation was removed.

Both focused display invocations now complete with aggregate exit 0:

| Target | Checkout | Invocation | Display case |
| --- | --- | --- | --- |
| ARM | `spark-3:acpi.TZlHA9q2` | `run-1793034485257670155-952062` | `aarch64-display-1793034496981889720-952062` |
| x86 | `spark-2:acpi.RJOYUTBn` | `run-1793034487558903107-556660` | `x86_64-display-1793034499728089184-556660` |

Both report one real PCI root, one bus window and one authorized ECAM ID read.
ARM reports two memory windows; x86 reports four. Both retain Runtime counts
2/2/3/4, alias readback, unchanged roots, real display scanout and acknowledged
host-QMP termination. Both actual PPM hashes are
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, identical
to the already visually inspected accepted panels. No new screenshot content is
claimed and no image was synthesized from the scene graph.

## Compatibility matrix

Final stable implementation, ten expected outcomes per target, aggregate exit 0:

- ARM/KVM, spark-3 `acpi.2HE7UsHr`, invocation
  `run-1793034629426288559-982485`; display
  `aarch64-display-1793034782485894760-982485`.
- x86/TCG, spark-2 `acpi.RQBORfxr`, invocation
  `run-1793034630767598646-588261`; display
  `x86_64-display-1793034783172913436-588261`.

Both include Pass, deliberate Fail, destructor-fatal, capacity, malformed-table,
write-text, write-rodata, execute-data, retired-alias and Display. Every expected
outcome and both host/policy suites passed. Immutable evidence locations follow
the directory convention above; local session logs retain the entire invocation.
The extra matrix was required because FACS permissions and shared initialization
also affect the existing non-display images; no additional passing reruns are
needed absent new relevant changes.

Scope: persistent controller/timer ownership, post-handoff mapping guards,
owned deferred-work plumbing, authenticated shared FACS, real full interpreter,
root resources and ECAM access. No actual SCI event delivery, PCI device driver,
DMA, keyboard, browser, general concurrency, performance or whole-goal acceptance.
Independent acceptance is recorded separately.
