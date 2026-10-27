# ARM runtime hooks — paused checkpoint

Implemented ARM `is_foreground_context()` using the successfully installed
bootstrap MPIDR affinity and actual IRQ-entry depth. IRQ assembly increments the
depth after saving its scratch registers and decrements before return; it still
calls no C/Rust callbacks. The identity is published only after successful GIC
initialization. Generic bootstrap checks false before installation and true after
both timer and Runtime IRQ exercises.

ARM `Active::present_display()` now reuses the retained framebuffer through a
scoped exclusive borrow, preserving WB cache cleaning/NC ordering and the one-shot
external claim. Generic desktop rendering now exercises this owned operation
after dropping the external handle, without adding extra redraw passes.

## Actual run — FAILURE retained

`scripts/remote.sh run --target aarch64 --case display` on Spark3, max eight jobs,
nightly-2026-10-26. Wrapper exit **1**; no acceptance claim.

Checkout `run.hnH7XB9v`, invocation `run-1793081766391406873-1027363`, guest
`aarch64-display-1793081779542994464-1027363`. Release build and image layout pass.
Serial progresses through foreground assertions, timer/Runtime IRQs, owned views,
and display cache reporting/redraw. It then fails at:

```
ACPI runtime failure=Device(Claim { stage: BusMasterEnabled, source: Denied })
TEST FAIL
```

No verified screenshot exists. This run does not establish final display or
native input acceptance. Source hashes match the guest manifest for all four
changed files. Full immutable source and ELF remain in the remote invocation;
local command, serial, QMP and hashes are in evidence/.

## Resume point

Do not weaken PCI admission. ARM still uses launch v1 and installed Ubuntu
AAVMF 2024.02-2ubuntu0.10, whose modern virtio transport enables BME before the
kernel's ordinary claim. X86 already has a separately authenticated idle-handoff
contract; ARM needs its own exact firmware/launch premise.

Read-only investigation found the pinned edk2 source at
`spark-2:/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/source/`.
`OvmfPkg/Virtio10Dxe/Virtio10.c`, `Virtio10BindingSupported` accepts modern IDs
0x1040..0x107f. A possible controlled ARM firmware derivative could decline
modern input (0x1052) and network (0x1041) binding while retaining virtio block
boot support. This is a proposal only: **no firmware patch/build was started**.
Alternatively establish the exact installed ARM firmware idle-input premise and
reuse the authenticated reset-before-BME-clear handoff. Network firmware must
also exclude genuine VirtioNetDxe queue initialization/option ROM execution.

Installed Spark3 CODE SHA256:
`545e2eda871a00dba51c0df48a34829fe3b0de6ec10ea760c75f1fc1c6a29dc5`.
Installed pristine VARS SHA256:
`b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f`.

The new hooks remain pending scoped source/policy review. No local builds/tests,
new x86 guest, firmware mutation, or background run remains active.
