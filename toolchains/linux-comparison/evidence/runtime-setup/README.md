# Linux desktop readiness only

Actual Spark3 ARM Linux guest with temporary build resources 8vCPU/32GiB.
Xorg modesetting uses software-only virtio-gpu-pci, AccelMethod none, 1280×800.
QMP captured a genuine X11 message window; separate left-button down/up events
at its observed button closed it with exit0/inactive. This checks guest display
and physical input only, not Ladybird or Speedometer acceptance.

The recorded QMP history also retains unsuccessful setup attempts: GPU hotplug
was rejected (added at a subsequent clean boot), anonymous QOM paths were not
valid screendump device IDs, and this pinned QEMU lacks PNG encoding. A single
GPU display now permits default QMP screendump; its PPM was losslessly converted
to PNG for inspection. Earlier dual-display default screenshots captured the
blank firmware ramfb, not the Xorg display. No screenshot was fabricated.

Before measuring, restore 1vCPU/2GiB, reapply the volatile fixture route, start
Xorg/Openbox, verify content viewport960×668/DPR1, and use genuine Ladybird.

The `fc-match sans-serif` CLI probe returns Mono because the CLI parses the
hyphenated name with FcNameParse. This is the already diagnosed derivative09
query issue, not evidence of the corrected engine's selection. The Linux
engine receives the exact portable FontPlugin literal-family patch; actual
browser font selection still requires verification after it builds.
