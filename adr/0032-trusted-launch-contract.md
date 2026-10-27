# ADR0032: Explicit boot provenance for the bounded emulated DMA path

Status: implemented; focused host proof passes, guest and source review pending.

ACPI describes firmware topology but cannot prove absence of an unreported
translator or passthrough backend. The first DMA domain therefore requires an
explicit trusted launch contract as well as authentic namespace, remapper,
exclusive device, cache and owned-RAM checks. Board compilation alone is not
permission to call its unsafe platform constructor.

The harness writes a board-specific exact declaration as a Limine module.
The declaration identifies the reviewed QEMU machine/version and executable
hash, 512 MiB single-CPU configuration, built-in emulated PCI endpoints, and
absence of remappers, passthrough, external device backends and hotplug. It
requires immutable topology for every domain lifetime. This is trusted boot
provenance, **not cryptographic hardware attestation**. The harness, bootloader,
firmware and kernel remain the trust boundary, as for existing boot responses.
An operator must not copy this declaration onto unknown hardware or a changed
QEMU configuration and treat it as a truthful launch assertion. New hardware
needs a new board proof; there is no generic identity-DMA fallback.

`xtask::launch::validate_base` rejects every unlisted launch option, extra or
missing singleton option, unknown/duplicate device and altered memory/CPU or
machine setting. Only the reviewed boot storage, graphics, keyboard and tablet
are admitted. Native network/block additions must extend this finite contract
with their real backend semantics before use. File arguments cannot contain
commas/newlines that inject QEMU suboptions. X86 subsequently adds only the
existing board-generated serial/SPCR arguments and pinned ROM directory; the
private QMP pump adds its stop/control transport and supports no device hotplug.
Both actual QEMU executables are copied per invocation, hash-verified and made
read-only before launch. The existing firmware/ROM and source/image evidence
remains; the launch module is included in image hashes and the read-only FAT.

The kernel requests modules and validates exactly one matching module command
line and byte-for-byte contents **before owned-table takeover**. The returned
private `Verified` token retains no module pointer or slice. Existing boot
memory normalization reserves module extents and omits them from active
mappings; Frames never allocates those extents. The token's platform method is
the sole new trusted call into `board::dma::Platform::from_boot_contract`; the
board still inspects authentic interpreter-owned tables and applies its finite
platform rules. Neither the module nor this token alone maps a DMA buffer,
enables bus mastering or supplies a physical device address.

Tests on Spark3 `input-config.D36JUgye`: missing launch validator failed first;
then the focused test passed for both canonical target configurations and
rejected added VFIO, IOMMU, memory-backend, tap/network devices, duplicate machine
selection and SMP changes. The new guest evidence verifier rejected previously
accepted namespace serial for lacking the launch marker. These are not guest
admission or DMA claims. Further guest proof and review are retained separately.

New unsafe sites are confined to the request's link-section attribute and the
reviewed board-constructor call in `kernel/src/boot_launch.rs` (2). The pure host
validator introduces no unsafe code. The `DmaAddr` producer is separately
reviewed with ADR0031: the memory crate uses deny-by-default unsafe policy with
one narrowly allowed authority constructor, containing no unsafe operation.

The pinned [Limine configuration specification](https://github.com/Limine-Bootloader/Limine/blob/v12.9.4/CONFIG.md)
defines `module_path` and `module_string`. Module bytes use the existing pinned
Limine 0.6.5 `ModulesRequest`/`File::data` interface; no firmware discovery path,
DTB, POSIX service protocol or device address is introduced here.

## Parent guest proof and retained failure sequence

The first launch snapshot passed ARM but x86 timed out after the LAUNCH marker:
Spark3 launch.3xi7pElh/run-1793037027592162441-1447035; Spark2
launch.m5c8Q0Ow/run-1793037028853490903-1069629. No device claim was invoked.
A constructor-frame split also passed ARM but timed out on x86:
Spark3 host-frame.Jz8n8HZ0/run-1793037342165481651-1508366; Spark2
host-frame.TJvT5YYu/run-1793037340903466007-1130752. These remain failures.
Linked stack-frame measurements and the corrected 1 MiB allowance are recorded
in ADR0017; no checks, timeouts or classifier rules were relaxed.

Corrected focused aggregate runs both exit zero with launch, namespace, input
function, timer and actual display evidence:

- Spark3 host-stack.TzByQfCB/target/xtask/logs/run-1793037466447979286-1535483/aarch64-display-1793037477926021613-1535483.
- Spark2 host-stack.RtrBOyW4/target/xtask/logs/run-1793037464996213498-1157650/x86_64-display-1793037476998445270-1157650.

Both preserve source/image/binary/firmware identities in immutable build
artifacts, mirrored under target/remote-evidence. This proves the trusted
module survives early capture and both guests execute the supported launch;
it does not prove actual Domain admission, DMA, BAR ownership or event delivery.
