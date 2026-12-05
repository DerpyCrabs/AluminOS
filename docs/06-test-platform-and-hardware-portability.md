# Test platforms and hardware portability

The shared runner builds and executes the same system on two CPU architectures:
Mind runs `x86_64` (bare-metal Intel Core Ultra 7 255H, Intel VFIO, or optional
NVIDIA RTX A2000 VFIO); `spark-3` runs `aarch64` with virtual graphics (do not
use `spark-1` or `spark-2`).
The inventory and commands are in [the runner guide](07-spark-runners.md).
VM runs use native KVM execution. A guest's ABI follows the selected machine;
application selection does not replace its kernel or runtime.

## Platform boundaries

- Architecture code owns the CPU ABI, interrupt entry, page-table format, cache
  maintenance, timer access and memory-ordering primitives. Shared services use
  those interfaces rather than machine-name or architecture feature gates.
- Board/device discovery supplies actual firmware, PCI, memory and CPU topology.
  QEMU machine definitions and physical-device quirks belong at this boundary.
  x86 clock and interrupt mechanisms are not assumptions of shared ARM services.
- Virtual and physical block, network, input and display devices implement the
  same service contracts. Device-specific acceleration depends on the available
  device and driver, not on a blanket restriction on another CPU architecture.
- DMA ownership, mappings, cache attributes and publication barriers remain
  explicit on both platforms. Successful emulation is not proof that missing
  hardware ordering or device teardown is correct.
- Preserve the selected device's authenticated firmware, QEMU and handoff
  contracts. Change a contract together with its executable validation rather
  than bypassing it through an alternate launcher.

## Verification

Build and run through `scripts/remote.sh`. Each computer has one complete system
image and one persistent root. Select applications and diagnostics at runtime;
do not introduce a kernel image for each test or self-stopping variants.

Host regression tests check shared contracts. End-to-end acceptance additionally
requires the actual guest: startup identity, rendered interaction, final host
validators, ordinary shutdown and verified persistent-root publication. Every
changed workflow must pass on both architectures before its goal is complete.

Read retained reports before repeating a failure. Keep serial/QMP chronology,
failed candidates, images and traces in ignored evidence directories. TCG or
other diagnostic configurations may supply evidence for a specific problem;
they do not replace native ARM or x86 system acceptance.

Physical-device qualification remains device-specific. For the A2000's VFIO
reservation, reset, audio and GPU teardown checks, use
[the A2000 guide](vfio-a2000.md). Adding USB or another device requires its driver
and launch/handoff validation in the shared runner; a handwritten QEMU command
is not a replacement system configuration.
