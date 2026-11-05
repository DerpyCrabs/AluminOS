# A2000 on Mind: operation and verification

Mind owns the physical RTX A2000. Spark 2 cross-builds native dependencies;
Git changes and commits are made on the desktop. Do not run desktop test binaries
or VMs as part of this workflow.

The GPU (`10de:2531`) and audio function (`10de:228e`) are reserved for `vfio-pci`.
The host retains Intel graphics. No ACS override or IOMMU bypass is used. Mind
is reachable over Wi-Fi; do not change its network configuration for GPU tests.

## Current scope

The current Ladybird port runs with Mesa/NVK rendering, Skia page rendering and
retained GPU composition. Earlier physical checks confirmed readable content,
window movement and multiple outputs, including HDMI 1280×720 at 120 Hz. Those
checks establish the display setup, not physical correctness of every later
image or proof that the browser produces 120 distinct frames/s.
The attempted USB-C 2560×1600@120 setup lost signal and is not qualified.

See
[the current engine recipe](../toolchains/cxx/current/README.md) for its exact
pin, executable checks and acceptance scope. Its library tests do not replace
physical validation of a newly built browser. Current-engine browser hardware
H.264 decoding passed two short silent-clip cycles with pixel validation in
`target/remote-evidence/mind/run.OzAWtcAV`. Native application integration,
broader media coverage and sustained 720p120 performance remain unfinished.

The native driver uses R615 firmware interfaces and original encoders based on
NVIDIA's MIT definitions. Implementation entry points include
`kernel/src/nvidia_gsp_init.rs`, `nvidia_gpu_vm.rs`, `nvidia_gr_channel.rs`,
`nvidia_display.rs` and `nvidia_dp.rs`. Display discovery and mode selection use
the connected display's capabilities; do not hardcode a monitor's EDID or timing.

## Build and run

Use `scripts/remote.sh`; it preserves source snapshots and reuses runner outputs.
Before another guest run, read `target/remote-evidence/mind/latest.json` and the
linked report. Inspect serial/QMP logs, timeout state and retained captures before
repeating a diagnostic. A guest `TEST PASS` or `result.txt` is insufficient:
`outcome.json` must cover the final host validators.

The explicitly selected hardware cases are `nvidia`, `nvidia-retained`,
`mesa-nvidia` and `browser-nvidia`. Other normal test cases use virtual devices.
The two browser/Mesa cases require `ALUMINOS_VFIO_ESP` to name the authenticated
cross-build FAT directory on Mind. Use the matching build recipe and archive;
do not mix a new kernel with older native libraries or reuse an earlier report
as evidence for a changed image.

```sh
ALUMINOS_VFIO_ESP=/absolute/mind/path/to/fat \
  scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout "$seconds"
```

The bounded VFIO cycle accepts 1..300 seconds. Select a duration appropriate to
the interaction being tested. If set, `ALUMINOS_VFIO_DRAG_SECONDS` must be positive
and shorter than the cycle. Do not turn a small regression into an unnecessary
multi-minute test.

For a requested physical observation, `ALUMINOS_VFIO_BROWSER_OBSERVE=1` leaves
the guest at its observation gate. Read the emitted `observation-ready.json` and
release only that invocation's gate after the user answers. Do not stop the VM
before asking what is visible. Shut down the guest before requesting cable
changes; do not reset or unbind a GPU owned by a live VM.

The separate `scripts/remote.sh vfio --target x86_64 --timeout 10` diagnostic
checks assignment and reuse through OVMF. Without an ESP it does not boot
AluminOS and does not qualify native rendering or physical output.

## Host ownership and recovery

Inspect the existing host state before changing it:

```sh
ssh mind 'lspci -nnk -s 04:00'
ssh mind 'ls /sys/bus/thunderbolt/devices'
ssh mind 'sudo -n journalctl -k -b --no-pager | tail -80'
```

Both device functions should report `Kernel driver in use: vfio-pci`.
`Kernel modules: nouveau` alone does not indicate an active driver. A changed
PCI address or IOMMU group requires inspection; never bypass isolation.
For a busy VFIO group, identify its owning QEMU process before any reset.
A blank A2000 monitor without a running guest display driver is expected.

One-time reservation was installed with
`scripts/remote.sh vfio-setup --target x86_64`. It owns
`/etc/modprobe.d/aluminos-vfio.conf`,
`/etc/modules-load.d/aluminos-vfio.conf` and
`/etc/mkinitcpio.conf.d/aluminos-vfio.conf` on Mind. Setup rebuilds initramfs and
briefly restarts GDM; it is not a normal iteration step. To undo reservation,
stop GPU guests, remove only those project-owned files, rebuild initramfs with
`sudo mkinitcpio -P`, then reboot. Do not unload nouveau using `modprobe -r`:
its soft dependencies can unload VFIO modules too.

## Evidence and historical material

Keep run output under ignored `target/remote-evidence/` and `target/` archives.
Preserve failed runs. Source regression checks live in `scripts/test-vfio-gpu.py`
and the relevant `tests/desktop-ux/`, kernel and Mesa tests; execute them on the
runners. Physical image correctness, frame delivery rate and input latency are
separate claims and need their own evidence.

The old chronological milestone diary contained obsolete pending-work statements
and repeated run details. Its complete tracked version is available with
`git show 49f04b1b:docs/vfio-a2000.md`; the migration also retained a local copy at
`target/document-archive/vfio-a2000-before-current-ladybird.md`. Refer to original
run archives for raw measurements rather than treating historical prose as the
current implementation status.
