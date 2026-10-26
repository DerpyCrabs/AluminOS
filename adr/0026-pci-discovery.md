# ADR0026: Native PCI configuration inventory precedes device authority

Date: 2026-10-26. Status: read-only native inventory accepted on both targets; see audits/2026-10-26-pci-inventory.md.

ACPI now supplies validated PCI root bus windows and MCFG configuration-address
calculation. The next component must enumerate that topology without duplicating
MMIO, adding architecture switches or treating firmware descriptions as exclusive
device resources.

Add `drivers/pci`, a dependency-free no_std Rust library forbidding unsafe code.
The frozen boundary is `ConfigRead::read(Address, usize, Width)` with an associated
native error type. The parent implements actual authorized configuration reads.
It projects validated ACPI bus windows into checked `BusWindow` and borrowed
`Root` descriptions, then invokes `enumerate(reader, roots, limits, callback)`.
Neither this crate nor this change modifies the workspace or firmware.

Enumeration is bounded and allocation-free, following configured type-1 bridges
from each root base bus. It validates root overlap, full bridge routing ranges,
parent containment, sibling overlap and repeated buses. Function-zero presence
and multifunction status govern additional function probes. Conventional
capability traversal detects malformed pointers, loops and decoded payload
bounds/overlaps. Unknown capability payloads remain opaque. The inventory carries
IDs/class/command, raw BAR slots, virtio metadata and MSI-X references for later
input/net/block work. No bus configuration, device reset or hardware writes occur.

Callbacks publish complete function descriptors. A failure preserves only the
already published prefix and returns native/validation/limit cause, address
context and counters. There is no silent success after truncation. Even a
successful scan covers only supplied roots and configured conventional topology:
unconfigured bridges are counted but not traversed; ARI/SR-IOV/extended
capabilities, CardBus enumeration and hotplug are not implemented. CardBus/unknown
headers fail explicitly; CRS needs an owner retry policy. The owner serializes
against topology changes and preserves mapping/read errors rather than reporting
false absence.

Copyable inventory never grants ownership. BAR reads cannot prove BAR size.
Virtio region lengths and MSI-X offsets cannot manufacture a BAR extent. A later
exclusive owner must prove BAR kind and complete extent/translation, acquire
mappings, IRQ resources and a real DMA domain, then negotiate/configure a driver.
There are no sizing writes, bus-master/MSI-X enabling writes or POSIX dependencies.

[Integration contract](../drivers/pci/README.md) documents the precise API,
limits and partial-result semantics. [Source anchors](../drivers/pci/evidence/sources.md)
record specification sections and inspected local boundaries.
[Test/build evidence](../drivers/pci/evidence/README.md) records test-first failure,
12 passing focused tests and both freestanding library builds exclusively on an
isolated Spark3 directory. Genuine live inventory remains a parent integration
requirement; this ADR does not claim working device drivers, DMA or input.

## Native adapter addition — 2026-10-26

Implemented `kernel/src/pci_guest.rs` and pure checks in
`tests/architecture/src/pci_guest_tests.rs`. Parent retains ownership of workspace,
module/dependency/policy wiring and actual guest execution. The adapter's source
unsafe count is **zero**, enforced with `forbid(unsafe_code)`.

Frozen Rust API (not a C ABI):

```rust,ignore
pub fn run<'h>(host: &'h BootstrapHost, acpi: &Acpi, roots: &PciRoots)
    -> Result<Inventory<'h>, Error>;
impl Inventory<'_> {
    pub fn functions(&self) -> &[aluminos_pci::Function];
    pub fn summary(&self) -> aluminos_pci::Summary;
}
pub const MAX_FUNCTIONS: usize = 128;
```

Inventory owns complete records in a private, fallibly preallocated Vec and
borrows the Host solely to protect eventual deallocation. It is not Clone, Send
or Sync and exposes no Vec extraction. The host is the actual installed
sole-bootstrap-thread `BootstrapHost`; ACPI and root inputs must be from its
retained interpreter session. Real root windows are projected through checked
arithmetic into fixed root/window arrays (16 roots, 16 bus windows per root).
Empty roots, invalid projections and same-segment overlap across **all** root
windows fail before allocation or PCI I/O. No synthetic root is probed.

`NativeReader` validates address/width, finds the authentic matching `PciRoot`,
and invokes `PciRoot::configuration_address(acpi.mcfg(), ...)` before **every**
read. It uses actual `Host::pci_open`, `pci_read`, and `pci_close`. One RAII native
handle is reused within a function and closed before opening the next function;
no handle survives returned inventory. Firmware validation errors, Host mapping,
capacity and read errors propagate, never become an absent vendor ID. Host's
retained mapping capacity remains a genuine possible failure; 128 inventory
slots are not a promise that native resource capacity supports every topology.
No duplicated MMIO backend or fake ConfigRead/Host is introduced.

An affine private RAII guard takes the real `Host::disable_interrupts` token and
restores it once in Drop. It retains neither Host admission nor a Runtime borrow.
It surrounds Vec reserve, enumeration and error-path cleanup. All heap-owning
locals are declared after the guard, so unwinding and early returns free them
before restoring IRQs. The callback is an internal bounded push only; no user
callback, C callback or retained lock runs through this path. The existing
Runtime mapping guard preserves the outer mask token.

`Inventory::drop` obtains a fresh IRQ guard, takes the Vec out, frees it while
masked, and leaves an empty Vec for automatic field destruction after restoring
the incoming IRQ state. Dropping inventory after `run` returns is therefore
covered too. This uses the actual Host's growable allocation ledger implementation;
no assumptions about the obsolete fixed 2048 allocation ceiling are introduced.
No hardware/device/BAR/DMA authority is minted.

Errors are `Preflight`, `NoMemory`, or `Enumeration(Failure<ReadError>)`. On scan
failure, partial records are deliberately destroyed under the mask and only the
cause, address context and progress counters escape. A 129th present function
fails with the enumerator's Limit; inventory is never silently truncated.
Successful inventory retains the generic enumerator's configured-conventional-
topology limitations, including counted unconfigured bridges.

### Native adapter verification and saved evidence

All builds/tests ran only on isolated Spark3 (`spark-acb5`) under
`/tmp/aluminos-pci-guest-v0HNJm0A`. No local build, QEMU, guest, agent, commit or
parent source/wiring modification was performed. Compiler concurrency was capped
at eight jobs. Compiler: rustc 1.101.0-nightly, commit 76456a688, 2026-10-25.

The isolated `repo` snapshot adds the PCI dependency and a dedicated test target
only in its copied manifests. Its new `pci_compile_fixture.rs` copies the actual
kernel entry source, includes the new adapter, and retains a typed function
pointer to a wrapper that calls `run`, checks the owned records against Summary,
and explicitly drops Inventory. Thus both full kernels compile/link the **real**
BootstrapHost, native reader and inventory destructor, without a replacement Host.
`llvm-nm --demangle` on both resulting ELF files confirms retained symbols for
`compile_owned_inventory`, `NativeReader` reads and Inventory/Device drop glue.
The first x86 build only retained `run`; the final build additionally retains
getter/destructor use through this wrapper. Nothing was executed as a guest.

Commands in the isolated repo (PATH uses `$HOME/.cargo/bin` explicitly):

```sh
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo test --offline -j 8 \
  -p aluminos-platform-tests --test pci_guest_preflight
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo rustc --offline -j 8 \
  -Zbuild-std=core,alloc -Zbuild-std-features= -p aluminos-kernel \
  --bin pci-compile-fixture --release --target x86_64-unknown-none
CARGO_BUILD_JOBS=8 $HOME/.cargo/bin/cargo rustc --offline -j 8 \
  -Zbuild-std=core,alloc -Zbuild-std-features= -p aluminos-kernel \
  --bin pci-compile-fixture --release --target aarch64-unknown-none
```

Saved logs in the isolated directory:

- `red.txt`: five pure tests against the initial empty adapter fail compilation
  with missing helper/type errors, before implementation.
- `green.txt`: all five tests pass in 0.00s (checked arithmetic/translation,
  root windows, cross-root overlap including non-base windows, capacities,
  address/width/alignment/range conversion). No fake hardware access is exercised.
- `x86_64.txt`: final full kernel fixture release compile/link passes, 2.20s.
- `aarch64.txt`: full kernel fixture release compile/link passes, 10.32s.
- `symbols.txt`: retained native adapter and destruction symbols in both ELFs.
- `environment.txt`: compiler, runner and exact source/fixture/ELF hashes.

Source hashes, matching the formatted files returned to the parent checkout:

```text
9709fdb41d5e1424bcde39f41790cdeccd9f9ecfcaa977cc5669b5c7e138557c  kernel/src/pci_guest.rs
f08c668750b0691d698920654b3ede37f9fded249a1e710fe4e5846134fc404a  tests/architecture/src/pci_guest_tests.rs
04b036ef70d47b728aef176a5120d626361d50cd287f1a7cf66a714ff5585727  fixture snapshot kernel/src/acpi_host.rs
```

Evidence hashes:

```text
82f37a3e87f425119684de457dbf0e989a50008b72856d61762eeede5685b064  red.txt
85433e10c790641b042e1d629d7364be70afa5af373ff7f8f1a79c9998c824a9  green.txt
2c48fc7a3bd4eb055a505d1957fd049b94b9048d6ada6802135aa91c9d19bcf9  x86_64.txt
e82f47fec9a0abefa77648fa65ee44d1b667b51e3343bce107ee8485d0187bfb  aarch64.txt
9cd0357a0b5f6862aa1eb484546375f2f2f79a1d3af22c1fb37e5f5bf9e3cc78  symbols.txt
503d469e6937c39293e50aeba670a550d3c3d148d46f8cb4f0ca7a0525f45451  environment.txt
```

Source review anchors: `BootstrapHost` native `Host` implementation's PCI
open/read/close and disable/restore methods; `MaskStack` affine LIFO restoration;
Runtime mapping guards in both architectures; `BootstrapHeap` IRQ contract;
firmware `PciRoot::windows/configuration_address`; and `aluminos_pci::enumerate`
callback/Limit semantics. These are compiled production sources, not substitutes.
The checks do not execute native IRQ restoration or hardware reads. Parent must
still integrate and capture genuine full inventory on both live guests after its
ACPI compatibility matrix. No driver, BAR extent, DMA or input success is claimed.

## Parent live integration, 2026-10-26

Workspace, kernel and host CI now include the real PCI crate and native adapter.
`acpi_guest::start` enumerates genuine interpreter roots through the installed
Host, requires a nonempty complete result, copies numeric summary evidence and
drops the owned inventory under its IRQ guard. No device authority is minted.
The existing namespace verifier now also requires a unique complete inventory
marker before TEST PASS. On Spark3 it first rejected the previous accepted
ACPI display log because the marker was absent.

Focused display runs, with host suites and policy checks, both exited zero:

- Spark3 `pci.LeCthxNu/run-1793035610070970505-1163353/aarch64-display-1793035622080143627-1163353`: roots=1, buses=1, functions=2, reads=101.
- Spark2 `pci.fr7zK5ZB/run-1793035612735621046-779846/x86_64-display-1793035625288051785-779846`: roots=1, buses=1, functions=6, reads=157.

Paths are relative to each runner's `/home/crab/Projects/AluminOS-runs/` with
`target/xtask/logs/` between checkout and invocation. Full immutable source,
ELF, QEMU and firmware identities are retained; local mirrors are under
`target/remote-evidence/<runner>/<checkout>/logs/`. Both real PPMs retain SHA256
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, matching
the previously inspected panels. No extra compatibility matrix was rerun.
No unsafe additions. Independent finite-tranche review accepted: `audits/2026-10-26-pci-inventory.md`.
