# AluminOS roadmap

Goal: one command per target builds, boots and verifies a windowed desktop running
native Ladybird against a real host-served HTTPS page, with system IME and
clipboard. Targets are aarch64 QEMU virt/KVM and x86-64 QEMU q35/TCG.
All execution stays on spark-2/spark-3; no real hardware in this phase.

Status is evidence-based: **verified** means the stated scope passed its checks;
**implemented** may still need guest integration. Neither means the whole goal
is complete. Update this file when a feature lands, a guest result changes, or a
new prerequisite is discovered. Keep checks focused on changed behavior and real
blockers; do not repeat passing checks without a reason.

## Foundation and execution

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Reproducible Limine boot, pinned firmware, immutable build/guest evidence | Verified on both targets | Retain through later changes |
| ACPI-only early discovery through uACPI; serial and board termination | Verified on both targets | Full native Host, namespace/root resources and real ECAM reads verified on both targets |
| Shared typed memory model and page-table builder; both hardware encoders | Verified host tests and both-target builds | Use for the allocator and device mappings |
| Owned 4 KiB active page tables, retained boot/ACPI storage | Accepted on both targets; resolved memory exceptions retired | Runtime mapping and reclamation remain separate work |
| Capacity/corrupt-table rejection before activation | Verified in guests on both targets | Include in final memory result |
| Hardware write/NX/retired-alias protection probes | Verified on both targets; all sixteen images pass | Retain targeted regression coverage |
| Heap allocation/deallocation | Verified host tests, both builds and filesystem guest smoke | Replace bounded bootstrap capacity for larger runtime workloads |
| Physical-page allocation and ownership/reclamation | Accepted real writes, release/reuse and display coexistence on both targets | Runtime mapping, growable heap and DMA remain separate |
| Growable application heap and low virtual-address GC allocations | Not implemented | Browser allocations exceed the bootstrap arena; validate Ladybird pointer representation on both targets |
| Component crash unwind/restart | Accepted owned filesystem panic cleanup, two fresh restarts and destructor-panic termination on both targets | Extend the scoped boundary to actual application components |
| Scheduling and component heap accounting | Not implemented | Extend the initial owned restart boundary to concurrent components |
| Interrupt interface with GICv3 ITS/LPIs and LAPIC/MSI-X | Both backends source-reviewed; timer IRQ guests pass both targets; SCI/MSI-X/LPI delivery pending | Both backends before driver consumers |
| Timer interface with generic timer and TSC deadline | Accepted real arm/cancel/rearm with surviving display on both targets | Both hardware backends before scheduling consumers |
| SMP bring-up interface and both implementations | Not implemented | ACPI discovery, owned per-CPU state and ARM-correct publication |
| Runtime memory attributes and mapping operations | Accepted additive low-VA mappings, rejection/recovery and display coexistence on both targets | Both post-IRQ RAM mapping probes and ACPI/ECAM integration pass; DMA admission pending |

## Storage and services

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Native filesystem interface and RAM filesystem | Verified host tests and booted CRUD smoke on both targets | Expose to native services and load application resources |
| Persistent filesystem | Not implemented | Device-class block interface and initial block driver |
| Future ext4 backend | Planned | Implement the same filesystem interface over block storage; applications must not depend on RAM internals |
| PCI discovery and device-class block/net/input/display traits | Root discovery/ECAM verified both targets; bounded PCI inventory host-tested, live adapter pending | ACPI MCFG discovery, typed registers, DMA ownership and interrupt routing |
| QEMU-supported hardware drivers | Not implemented | Specification-based drivers behind those traits; QEMU details stay in boards |
| Networking, DNS, TCP and TLS | Not implemented | Real host HTTPS connectivity and certificate handling |
| Time, entropy, configuration and resource loading | Not implemented | Supply browser/TLS prerequisites through direct native calls |

The initial filesystem is volatile, uses owned Rust data and has no POSIX file
descriptors. Both kernels now exercise it through the real heap during boot;
there is not yet a desktop or application-facing service. Its backend-neutral
interface leaves ext4 available without changing callers.

## Desktop and browser

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Display output and CPU renderer behind a renderer trait | Accepted real framebuffer panels and matching QMP screenshots on both targets | Interactive desktop; GPU implementation stays outside this phase |
| System-owned retained scene graph | Geometry, clipping, paint order and retained panel update displayed on both targets | App ownership, damage and per-output rendering |
| Windows, focus, shortcuts and pointer/keyboard input | Not implemented | Direct system components and input-device integration |
| Text shaping, fonts and system IME | Native US Latin/dead-key IME host-tested; no runtime input yet | Composition/commit handling shared by native applications |
| System clipboard and copy/paste | Owned text clipboard and focused commands host-tested; no runtime frontend yet | Ownership-based content transfer and browser integration |
| C/C++ toolchain and libc personality | Real libc/compiler-rt and 22 complete engine archives built on both targets; 108 personality imports remain | Implement direct native service calls and TLS/startup; POSIX shapes stay inside the personality |
| Browser resource image and dependency sysroots | ICU/OpenSSL/SQLite/CPU Skia/fonts built both targets; real canvas objects/bindings; full LibWeb/native service bindings pending | CPU WebGL-unavailable mode implemented; finish typed native bindings and bundle resources |
| Native Ladybird platform/frontend | Not implemented | Port LibWebView and required runtime dependencies; no browser rewrite |
| Real HTTPS page in a desktop browser window | Not implemented | Integrate networking, resource storage, rendering and input |
| End-to-end typing through IME and copy/paste through system clipboard | Not implemented | Exercise visible browser behavior on both targets |

## Completion gates

- One command on each target builds, boots and verifies the complete requested
  desktop/browser interaction. Current `scripts/remote.sh test --target all`
  verifies bootstrap/memory cases, not the desktop goal.
- Both targets remain required. ARM/KVM carries heavy development runs; x86/TCG
  verifies the full supported behavior matrix.
- Relevant architecture reviews, real guest outcomes and focused regression tests
  accompany changes. Current bootstrap shortcut expiries are not waived by this
  roadmap; memory acceptance and remaining runtime/unsafe/unwind obligations are open.
- Performance CI compares native paths with Linux guests under identical QEMU
  settings. **Not implemented; no performance claim yet.**
- Final audit must substantiate the whole goal and hardware-specification design,
  not merely accept isolated modules. Hypervisor and real-GPU work are out of scope.

Latest verified runtime evidence:
[sixteen-image memory and filesystem matrix](audits/2026-10-26-filesystem-memory-matrix.md).
New component behavior: [unwind and restart matrix](audits/2026-10-26-component-runtime-matrix.md).
Display behavior: [twenty-image matrix and actual screenshots](audits/2026-10-26-display-matrix.md).
Scoped acceptance: [memory and filesystem audit](audits/2026-10-26-memory-filesystem-acceptance.md).
All four bootstrap exceptions are retired with independent acceptance, including
[component unwind/restart](audits/2026-10-26-component-unwind-acceptance.md).
The declared stage remains M1; general component loading, scheduling and resource
accounting remain open. No expiry was extended.

Latest bounded mapping evidence: [runtime record](audits/2026-10-26-additive-runtime.md).
Both original aggregate runs exposed a host-wrapper import failure; corrected host
checks passed separately without repeating the passing guests.
Scoped [additive mapping acceptance](audits/2026-10-26-additive-acceptance.md)
excludes IRQ integration, unmapping and reclamation.

In progress: [persistent native runtime](adr/0022-persistent-platform-runtime.md) and
[full uACPI Host](adr/0021-acpi-native-host.md) have source review and both-target guest proof;
[independent runtime acceptance](audits/2026-10-26-native-acpi-acceptance.md) is complete for that scope. The [reserved work queue](adr/0024-reserved-deferred-work.md)
now backs the installed native Host; broader asynchronous service work remains.
Browser compile-only evidence: [22 engine archives and remaining LibWeb seam](toolchains/cxx/BROWSER.md);
no C++ target execution or browser success is implied.

Current runtime evidence: [native ACPI runtime record](audits/2026-10-26-acpi-runtime.md).
The measured fixed-ledger exhaustion was corrected; all twenty expected outcomes
now pass. Original failures and diagnostic derivatives remain recorded.
