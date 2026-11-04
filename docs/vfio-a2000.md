# Mind A2000 passthrough mode

The Mind 2s RTX A2000 is dedicated to QEMU. Both `10de:2531` (GPU)
and `10de:228e` (audio) bind to `vfio-pci`; nouveau is blacklisted on this
host. Intel graphics remains available to the host. Connect the host monitor
to Mind rather than A2000. No ACS override or IOMMU bypass is used.

Ordinary `scripts/remote.sh run`, `test`, and `demo` retain their existing
virtual GPU configuration. They never capture A2000. The VFIO mode is a
separate diagnostic, not an extension of the normal acceptance results.

One-time host reservation (already applied on Mind):

```sh
scripts/remote.sh vfio-setup --target x86_64
```

This stops GDM once, binds both functions to VFIO, and restarts GDM on the
remaining GPU. It installs `/etc/modprobe.d/aluminos-vfio.conf`,
`/etc/modules-load.d/aluminos-vfio.conf`, and
`/etc/mkinitcpio.conf.d/aluminos-vfio.conf`, then rebuilds both installed kernel
initramfs images. Existing differing files are rejected. It does not reboot.
The blacklist is host-wide for nouveau; this machine has only one NVIDIA GPU.

Explicit passthrough diagnostic:

```sh
scripts/remote.sh vfio --target x86_64 --timeout 10
```

Two QEMU/KVM + OVMF cycles each run for the specified number of seconds.
The test checks guest PCI enumeration of both NVIDIA functions after firmware
initialization, VM running state, and clean QEMU exit. The second cycle tests
reuse after releasing the first VM. Both functions remain bound to VFIO after
success or failure. A2000's option ROM is disabled and virtual VGA retained:
this is PCI assignment verification, not physical display, rendering, VRAM,
CUDA, native AluminOS NVIDIA-driver, or suspend/resume validation.

The diagnostic uses the host QEMU and OVMF, unlike the pinned standard test
profiles. To additionally boot an existing long-running x86 AluminOS ESP
prepared by the normal build process, supply its **Mind-local** directory:

```sh
ALUMINOS_VFIO_ESP=/absolute/path/to/build/fat \
  scripts/remote.sh vfio --target x86_64 --timeout 120
```

This is experimental: KVM/host CPU, default virtual VGA, and additional PCIe
hardware differ from standard launch contracts. Short self-terminating test
images fail this diagnostic's running-state assertion. No native NVIDIA
rendering is implied. Without ESP, only OVMF boots. This optional ESP path has
not been exercised by the initial hardware validation.

The profile checks exact PCI IDs at `04:00.0/1` and rejects unrelated endpoints
in the IOMMU group. Bridges are allowed and stay on the host. If BDFs/topology
change, inspect them before updating the profile. A host lock prevents concurrent
profile runs; active VM ownership is additionally enforced by VFIO.

Evidence, including failed attempts, is retained under
`target/remote-evidence/mind/`; `latest.json` locates the report. Per-invocation
`outcome.json` records aggregate status; `cycle-*/outcome.json` covers each VM.
Source regression checks: `python3 scripts/test-vfio-gpu.py`.

To undo persistent reservation, shut down GPU guests, remove only the three
project-owned config files listed above, run `sudo mkinitcpio -P`, and reboot.
Do not use `modprobe -r nouveau` as a reservation step: its soft dependencies
can also unload unused VFIO modules. Setup unloads nouveau alone with `rmmod`.

## Troubleshooting and reboot verification

After a cold boot or reconnect, inspect without changing driver ownership:

```sh
ssh mind 'lspci -nnk -s 04:00'
ssh mind 'ls /sys/bus/thunderbolt/devices'
ssh mind 'sudo -n journalctl -k -b --no-pager | tail -80'
```

Both functions must report `Kernel driver in use: vfio-pci`. The separate
`Kernel modules: nouveau` line only lists a compatible module; it does not mean
nouveau is loaded or owns the GPU. `test -d /sys/module/nouveau` checks whether
it is actually loaded. Persistent config and both initramfs images were checked;
reservation after reboot still needs a cold-boot check.

* Missing dock: check its power, Thunderbolt cable and authorization first.
* Dock present but GPU missing: check slot power and seating with power off.
* Group mismatch: inspect every group member; do not bypass isolation with ACS
  override. BDFs can change after reconnecting through another port.
* VFIO busy: inspect `sudo fuser /dev/vfio/<group>` and the owning QEMU process;
  do not unbind or reset a device that a VM is using.
* Failure after a previous guest: read the retained QEMU stderr, QMP and kernel
  logs before another attempt. A full power cycle of the dock may be necessary;
  a successful firmware-only cycle does not prove reset after a real GPU workload.

A blank monitor attached to A2000 is expected while it belongs to VFIO without
a guest display driver. This diagnostic keeps a virtual VGA device and disables
the A2000 option ROM, so even a successful run does not promise output there.
Use Mind's Intel display output or SSH for host access.

If setup fails, its three persistent config files may already be installed even
though live binding failed. Inspect `host-state.json`, `outcome.json` and the
setup transcript; either retry setup or perform the documented undo procedure.
Failure reports are retained alongside passing reports, not overwritten.

## Native R615 bootstrap milestone

`scripts/remote.sh run --target x86_64 --case nvidia --timeout 120` builds the
separate native test image and runs two complete VM cycles. It now verifies
Falcon coherent DMA, VBIOS FWSEC/FRTS, GSP boot, a successful GMC `GSP_INIT`
response (896 bytes on this A2000), authenticated `EXEC_HS_BINARY`, normal
suspend, FWSEC-SB, Booter Unload, WPR2 removal, and post-FLR GFW completion.
The native implementation has no Linux/DRM interface. Register and wire facts
come from NVIDIA's MIT source; firmware binaries retain their separate license.
The later milestones below culminate in the verified stage-3 copy, IRQ and
controlled fault-recovery path.

Firmware is pinned to **615.78.08**, including the matching separate `ucodes`
image. Obtain NVIDIA's `open-gpu-kernel-modules` tag `615.78.08` and the matching
`NVIDIA-Linux-x86_64-615.78.08.run`, extracted with `--extract-only`.
Prepare inputs on the build runner, without installing a Linux driver:

```sh
python3 scripts/prepare-nvidia-firmware.py \
  --source /path/to/open-gpu-kernel-modules-615.78.08 \
  --package /path/to/NVIDIA-Linux-x86_64-615.78.08
scripts/remote.sh host-test --target x86_64 --case nvidia
scripts/remote.sh run --target x86_64 --case nvidia --timeout 120
```

The preparer verifies NVIDIA's MIT extractor, adapts its NvU64 array reader
in an ignored working copy, verifies all five outputs against the launch
contract, and retains the package license. Inputs live under
`target/nvidia/firmware/615.78.08/` on the runner; `remote.sh` does not transfer
ignored firmware inputs. The kernel build checks every binary digest again.

Verified hardware evidence: `target/remote-evidence/mind/run.p0XdXmMm/`
(two successful init/unload cycles). Host regression evidence:
`target/remote-evidence/mind/run.Cm4TiBZr/`. Raw earlier failures remain in
sibling invocation directories. The older hardware report's prose predates
the expanded GSP acceptance wording; its serial logs contain the successful
GSP assertions, and the updated validator was replayed on both saved logs.


The next native milestone enables R615's explicit opt-in for version-specific
RM RPC (`UNSTABLE_INTERFACE_SUPPORT_RPC`). `HOST_OS_TYPE` remains `OTHER`;
a diagnostic UNIX value did not fix RPC without that opt-in. The test now
allocates and frees client, device, subdevice, VASpace and local-memory objects.
It checks returned identity, lengths, allocation status, contiguous VRAM
attributes and bounds, then writes and reads all 64 KiB through PRAMIN with
two inverse patterns. An unknown class must return `NV_ERR_INVALID_CLASS`
(`0x22`) before valid teardown continues. Creating the VASpace object alone
is not GPU page-table/mapping verification, and PRAMIN is not copy-engine DMA.

Current two-cycle hardware evidence: `target/remote-evidence/mind/run.rCACfwSD/`.
Host regression evidence: `target/remote-evidence/mind/run.xDndB5o9/`.
The strengthened host validator additionally requires the RM/VRAM assertion;
`python3 scripts/test-vfio-gpu.py` covers missing/invalid proof fields.


The native VASpace now uses `IS_EXTERNALLY_OWNED`. A bounded native GMMU v2
builder creates five retained coherent-RAM page-table pages and maps a 64 KiB
VRAM extent in the 2 MiB VA region beginning at `0x200000`. Unit tests walk
the levels independently, check coherent-RAM versus VRAM PTEs, reject overlap
and overflow, and verify invalid guard entries. RM accepts the physical root
through `DMA_SET_PAGE_DIRECTORY` and releases it through
`DMA_UNSET_PAGE_DIRECTORY`; backing stays retained until teardown and FLR.
This verifies root binding, not GPU execution through the leaf mappings.
Legacy RPC `MAP_MEMORY_DMA` returned `NV_ERR_INVALID_FUNCTION` on this physical
GSP path, so that vGPU-specific mapping attempt is not part of the driver.

Root bind/unbind hardware evidence: `target/remote-evidence/mind/run.MEEITvhj/`
(two VM cycles). Host checks: `target/remote-evidence/mind/run.T9dmbAlK/`.
Failed mapping-attempt evidence remains at `target/remote-evidence/mind/run.MhSYcVR1/`.

## Native CE channel lifecycle

The test now allocates nine RM objects, adding a channel group, context share,
C56F channel and C7B5 copy object. It queries the firmware's class list before
requesting C7B5 and queries the method-save buffer size (20 KiB on this card).
COPY2 uses explicitly assigned ChID 1; NVIDIA's GSP path reserves ChID 0.
The 376-byte R615 channel parameters describe owned VRAM instance/RAMFC and
USERD storage, with coherent RAM for the ring and method-save buffer. The
allocation is 128 KiB: its first 64 KiB remains the PRAMIN data test; the second
half supplies channel backing. The native root stays bound until channels
are destroyed. All DMA backing remains retained through unload and FLR.

The test obtains the work-submit token, enables and disables the idle group,
then frees every object. This proves channel lifecycle, not command execution:
no GPFIFO entry is submitted yet, and GPU translation, fences and IRQ delivery
remain unverified. The host validator requires the channel assertion and
rejects missing, duplicate or incomplete evidence. Host tests cover descriptor
bounds, reply identity, reserved-channel selection and malformed class lists.

Reproduce with the same `host-test` and `run --case nvidia` commands above.
Hardware evidence: `target/remote-evidence/mind/run.QI1JEh0Z/` (both cycles,
including final host outcomes). Host checks: `target/remote-evidence/mind/run.odKilTZx/`.
Earlier rejected channel/class attempts remain in sibling invocation directories.


## Native GPU-VA copy and fence

The test submits an original 24-word C7B5 pushbuffer through C56F GPFIFO.
It queries `GET_CLASS_ENGINEID`, publishes one ring entry and USERD `GPPut`,
then writes the work token to the physical-function doorbell at BAR0
`0xBB0090`. Two non-pipelined, virtual-address transfers copy 64 KiB
RAM→VRAM→RAM. The second releases a one-word semaphore after a system flush.
Separate native mappings cover input, output, fence, pushbuffer and GPFIFO.

Acceptance requires all 64 KiB of output to match the input pattern, the input
to remain unchanged, and the remainder of the fence page to stay zero. An
independent PRAMIN read verifies that VRAM contains the new pattern, replacing
the inverse pattern left by the earlier CPU test. This establishes actual GPU
translation and copy execution, not just acceptance of a page-directory pointer.
The wait is bounded; unexpected timeout retains all DMA backing and records
fence and USERD positions. Orderly channel teardown, GSP unload and final FLR
still precede reclamation. The fault-recovery milestone below completes stage 3.

Hardware evidence: `target/remote-evidence/mind/run.jR63HG6d/` (both complete
host outcomes). Host regression evidence: `target/remote-evidence/mind/run.TfNHe8mf/`.
The earlier wrong-doorbell timeout is retained at
`target/remote-evidence/mind/run.4jEPjJFa/`; it is not claimed as recovery proof.
`host-test --case nvidia` now runs the CE tests explicitly, including an
independent command decoder that checks transfer ordering, virtual addresses,
flush and final semaphore release, plus GPFIFO bounds tests.


## Native MSI delivery

The exclusive PCI owner now programs a single MSI message only after validating
its capability chain, inactive MSI/MSI-X state and the authenticated direct DMA
domain. The platform permanently reserves the CPU vector; config writes require
readback and MSI is enabled last. The route remains tied to its original claim.

The A2000 test uses the GPU CPU-tree leaf trigger at BAR0 `0xB81640`, checks that
masking prevents delivery, then verifies two real interrupt entries separated by
W1C acknowledgement and rearming. It disables PCI MSI before restoring the GPU
masks. This proves the GPU→VFIO→LAPIC path, not CE completion notification.
The host validator requires this evidence separately from copy/fence results.

Hardware evidence: `target/remote-evidence/mind/run.2bjcJHSt/` (two complete
host outcomes). The stricter MSI validator was replayed on both retained serial
logs; hashes/results are in `target/a2000-research/msi-revalidation.json`.
Host regression evidence: `target/remote-evidence/mind/run.Kpt3nvTD/`.
The failed first register-window attempt remains in
`target/remote-evidence/mind/run.ObIqnEU6/`.


## Copy completion interrupts

The last C7B5 transfer now requests a nonblocking interrupt as well as the
flushed fence release. The driver queries GSP's kernel interrupt table, validates
its bounds and notification subtree, and uniquely resolves the COPY2 engine.
Only that source is enabled during submission. Acceptance requires one CPU IRQ,
the matching GPU pending bit, correct fence/data, and successful W1C clearing.
The A2000 reports vector 7; this value is discovered rather than hardcoded.

Hardware evidence: `target/remote-evidence/mind/run.pkmXFOy4/` (both host
outcomes). Updated validator replay: `target/a2000-research/ce-irq-revalidation.json`.
Host regression evidence: `target/remote-evidence/mind/run.GdzPBVsc/`.
The exploratory runs remain at `run.zJobc2Lp` and `run.vZN6Zm32` under the same
remote-evidence directory. The following milestone adds controlled faults and recovery.


## Verified stage 3: controlled fault and channel recovery

The test first submits a virtual read from unmapped GPU VA `0x300000`. It
requires a bounded fence timeout with zero completion IRQs, exactly one validated
GMC `MMU_FAULT_QUEUED` notification, successful channel/context/group destruction,
and unchanged input, output, fence/guard page and independently read VRAM.
All DMA backing stays owned throughout recovery. A replacement channel then
performs the verified 64 KiB round trip with fence and its GSP-selected IRQ.
Only successful GSP unload and FLR allow final DMA reclamation.

The wait has both a five-second clock bound and a ten-million-observation bound;
these hardware runs reached the observation bound in about 0.54 seconds.
Regression tests also exercise elapsed-time expiry, a frozen/backward clock,
DMA observation failure, malformed fault events and invalid host evidence.

Final evidence: `target/remote-evidence/mind/run.zLhJCdFx/`, with successful
`outcome.json` for both complete VM cycles and identical kernel hashes.
Host regression evidence: `target/remote-evidence/mind/run.0DtE6Oxk/`.
The earlier fault-dispatch failure remains at `run.Ry1gricS`; the exploratory
recovery run at `run.FsuiObHZ` predates the complete recovery validator.

| Stage-3 requirement | Verified outcome in each final cycle |
| --- | --- |
| PCI/VFIO DMA and IRQ ownership | Dedicated function pair, host IOMMU enabled, unsafe interrupts disabled, native DMA ownership, real MSI masking/acknowledgement/rearm |
| Reproducible GSP lifecycle | Pinned R615 images, authenticated HS callback, init/suspend/unload, WPR teardown and FLR |
| VRAM and GPU VM | Owned VRAM allocation, independent PRAMIN checks, actual transfers through our GMMU tables |
| GPU work and completion | 64 KiB RAM→VRAM→RAM, exact data, unchanged input/guard, fence and CE IRQ |
| Controlled error and restart | Unmapped-input MMU fault, bounded timeout, unchanged backing, channel recreation and successful replacement work; second VM cycle reuses the device |

Reproduce with the `host-test` and native `run --case nvidia` commands above.
This completes the bring-up goal through stage 3; rendering, browser APIs and
video decoding remain subsequent work.


## Native display discovery and EDID

The display bring-up goal now queries supported and connected display IDs through
an owned `NV04_DISPLAY_COMMON` object. It reads raw EDID for every connected ID,
validates the complete advertised block count and every checksum, and decodes
progressive separate-sync detailed timings from the base and CTA blocks.
Preferred timing comes from EDID, without fixed connector IDs, monitor identities
or resolution selection. Interlaced/stereo/bordered timings and short-video or
DisplayID mode descriptions are not yet candidates for this initial path.

The connected mini-DP→HDMI monitor supplies a 256-byte EDID, five detailed modes
and a preferred 1920×1280 at 60 Hz. These are observed values, not configuration.
Hardware evidence: `target/remote-evidence/mind/run.eXFV397T/` (both complete
host outcomes, including the earlier stage-3 checks). Host regression evidence:
`target/remote-evidence/mind/run.jZ5e7Dnk/`; `host-test --case nvidia` now includes
the generic display/EDID tests. Earlier discovery runs are retained at
`run.oCSQ3JWW` (old object-count validator rejection) and `run.QFyIbk8N`.

Display engine programming, link configuration, final hardware-filtered mode
selection, scanout and physical image verification remain unfinished.

The native path also queries signal type, output-resource metadata, OR pixel-clock
limit and (only for TMDS) DP dual-mode adapter capabilities. Clock units and
record identities are checked; adapter ceilings constrain the OR limit. The
current adapter reports TMDS, HDMI type 1 and 165 MHz. Its SOR index is unassigned;
DCB index and resource index are observations, not a routing policy. This does
not yet validate a complete mode or train a DisplayPort link.

Both native cycles: `target/remote-evidence/mind/run.0WnE5O51/`. Host regressions:
`target/remote-evidence/mind/run.VC5ITlyC/`. Updated output-capability validators
also passed against both saved native serial logs, with successful host outcomes.
Reproduce using the same `host-test` and `run --case nvidia` commands above.

## Native display engine and crossbar ownership

The probe now checks C670/C67D availability before allocating the display engine,
queries its caps and physical head count, and assigns connected SOR outputs via
RM's crossbar when advertised. Each assignment excludes earlier reservations,
checks both returned routing maps and is independently read back through
`SPECIFIC_OR_GET_INFO`. Fixed-routing devices use their reported resource index.
The display engine is freed before the common display object and GSP teardown.
These assignments are temporary until a head is actively driving the output;
there is still no display command channel, scanout or visible-image claim.

Both complete native cycles passed in `target/remote-evidence/mind/run.jJbu5HEV/`:
four heads and a firmware-selected SOR 0 for the connected monitor. Regression
suite: `target/remote-evidence/mind/run.70fIBBTC/`. Updated engine/route validators
also passed on both saved serial logs; transcript:
`target/a2000-research/display-routing-revalidation.txt`.
The failed non-null C670 allocation is retained in `run.WfrH1m1T`; the corrected
empty-parameter allocation follows NVIDIA's MIT modeset API usage. The intermediate
engine-only two-cycle run is retained in `run.nrqjRQfb`.

## Native C67D pushbuffer consumption

The core channel now imports a driver-owned coherent 4 KiB RAM page using the
R615 memory-list RPC, creates a bounded DMA context, supplies the physical
pushbuffer descriptor to firmware, allocates C67D and submits a subdevice-mask
command plus two protocol NOPs. Hardware GET must advance from zero to 12 bytes
within both a time and poll budget. Channel, context and memory-list object are
freed in dependency order; the host RAM allocation remains quarantined until
normal GSP unload and FLR complete. No PRAMIN command upload is used.

Both complete native cycles passed: `target/remote-evidence/mind/run.ThibjAqE/`.
Regression suite: `target/remote-evidence/mind/run.vPQD8QCk/`; extra missing,
duplicate and incomplete GET-evidence checks:
`target/a2000-research/display-core-validator-final.log`.
Retained failed runs: `run.50xWFdNa` (wrong memory class), `run.JRTwIDm9`
(successful header-only memory acknowledgement rejected), `run.WsLXQkzb`
(missing physical pushbuffer descriptor). `run.z1rKvqg8` verifies the intermediate
allocation/free path. Reproduce with the standard native and host-test commands.
This establishes command fetching only; update completion notifiers, mode setting,
scanout, synchronized frame changes and physical image verification remain open.

## Native display UPDATE completion

An owned 64 KiB instance table now binds display DMA descriptors independently of
RM's object namespace. The hardware hash table handles collisions, bounds every
physical extent and rejects duplicate bindings. Firmware receives the aligned
instance-memory descriptor. This is a hardware data layout, not a Linux ABI.

C67D now executes two ordered UPDATEs into different 16-byte slots in an owned
notifier page. Each slot starts at zero and must reach hardware FINISHED, with
bounded polling; all bytes outside the two slots remain zero. GET reaches 100
bytes. Host RAM stays quarantined until GSP unload and FLR, after channel teardown.
No framebuffer or mode is activated by these UPDATEs yet.

Both native outcomes passed: `target/remote-evidence/mind/run.Yt9dOLO3/`.
Regression suite: `target/remote-evidence/mind/run.nqyLEr5B/`, including instance
hash collisions, descriptor extents, notifier slots and completion-state decoding.
The unsupported firmware BIND_CONTEXTDMA attempt is preserved in `run.EbrRYDhs`;
MIT CPU-RM code shows that binding is implemented by the host instance table.

## EDID mode selection and staged raster

For the implemented RGB 8-bit TMDS path, mode selection prefers a representable
advertised preferred timing; otherwise it chooses the largest supported detailed
timing, breaking area ties by refresh rate. Analog/DP and unsupported protocols
are rejected here until their output validation exists. Pixel clock must fit the
reported transmitter/adapter limit, and timing/viewport fields must fit C67D.
EDID active-origin timings are converted to the sync-origin, inclusive blank/sync
coordinates required by the display engine, including computed frame-idle lines.

The probe reads armed SOR head owners, chooses unused heads within the reported
head count, submits ten raster/clock methods and checks every assembly-register
value. Both native cycles selected 1920×1280 at 60 Hz and passed:
`target/remote-evidence/mind/run.IiXnBd1G/`. Updated host validators passed on both
saved cycles (`target/a2000-research/display-raster-revalidation.txt`); regression
suite: `target/remote-evidence/mind/run.DJzCADdv/`. The rejected larger BAR mapping
is retained in `run.Td2hSIGN`; readback now uses the existing page-sized BAR-window
pattern. No head is activated yet; these are prepared assembly values, not proof
of a visible mode or a complete scanout configuration.

## Owned C67E surface and window preparation

The native path now checks C67E class support and reads the hardware head/window
availability masks. It selects available window IDs rather than assuming a window
for a connector. Each selected EDID mode gets a contiguous driver-owned coherent
RAM surface, 64-byte-aligned ARGB8888 pitch and page-rounded allocation. A bordered
four-color image is generated from the surface dimensions; row/allocation padding
is zeroed. The surface enters the owned display instance table with the selected
window's hardware channel ID.

Each C67E channel has its own imported pushbuffer and context. It fetches surface,
format, pitch, descriptor and non-tearing presentation methods; all seven assembly
values are read back before channel/context/import teardown. The backing surfaces,
pushbuffers and instance table remain owned until GSP unload and FLR. Window/head
ownership, interlocked activation and visible scanout remain unfinished.

Complete two-cycle hardware evidence: `target/remote-evidence/mind/run.tKNX6GSz/`.
Host regression suite: `target/remote-evidence/mind/run.yTIsARde/`. Surface tests
use a 257×129 image with row and allocation padding, independent of the monitor.
`run.fvuhIWjo` retains the first guest success rejected by the obsolete fixed RM
object count; validation now requires the base count plus three objects per window.

## Firmware mode feasibility

Before activation, the native path now allocates C372 and submits the complete
selected head/window configuration to R615 IMP (IS_MODE_POSSIBLE). The request
uses the selected hardware identities, raster totals, blanking, frame idle,
pixel clock and 1:1 RGB packed-four-byte pitch surfaces. It requests the minimum
dGPU virtual performance state and rejects an impossible mode or changed input
identity. Tegra-only bandwidth outputs are not interpreted on this discrete GPU.

Both complete native cycles passed with one head/window, possible=true,
minimum virtual state 0 and P8: `target/remote-evidence/mind/run.T1im9tZC/`.
Host regressions: `target/remote-evidence/mind/run.rmaicPOW/`; these cover sparse
hardware IDs, duplicate resources, response identity, unsupported modes, valid
zero performance outputs and missing/mismatched host evidence. The initial
incorrect Tegra-output requirement is retained in `run.FOTMaXQP` and
`run.9tLjn6Q5`. Mode feasibility is not activation or proof of visible pixels;
interlocked modeset and synchronized flips remain required.

## Verified physical scanout and synchronized flips

The native probe now activates the dynamically discovered head/SOR/window and
presents two distinct bordered ARGB8888 frames, each for eight seconds. Mode,
pitch, dimensions and hardware identities come from EDID and device capabilities;
there is no monitor-specific mode or framebuffer address. HDMI sinks identified
by EDID receive the firmware HDMI-enable control before activation. Core/window
updates interlock, and ordered window BEGUN timestamps confirm non-tearing
presentation. Teardown first presents a null surface, waits for its notifier,
then disables the SOR and verifies the armed route before freeing RM objects.

The earlier coherent-RAM surface milestone above only proved assembly staging.
Discrete ISO scanout requires VRAM. The driver now queries FB region information,
excludes reserved/protected/non-ISO regions, allocates disjoint 64 KiB-aligned
ranges in a probe-scoped arena, and registers them as MEMORY_LIST_FBMEM aliases.
This avoids exhausting GSP's private allocation heap. CPU-generated pixels are
uploaded through the saved/restored PRAMIN aperture with full readback. Aliases
are removed after blanking; arena ranges are never reused during the probe and
backing pushbuffer/notifier resources are retained through GSP unload and FLR.
This is native display output; GPU rendering, Mesa and browser acceleration are
not prerequisites and are not claimed by this test.

The user visually confirmed both bordered patterns and the color swap on the
A2000 mini-DP→HDMI monitor. The first visible run, `run.Ff92VXVu`, deliberately
remains recorded as failed: it incorrectly waited for a window presentation
notification after simultaneously turning off the head. Separating blanking and
output disable fixed that lifecycle error. Both subsequent complete cycles passed
in `target/remote-evidence/mind/run.jsVgDXL9/`. Earlier VRAM allocation failures
are retained in `run.RlzsW1vG` and `run.QSSq1MOM`; the region-query diagnostic is
`run.peUtoVdK`. All paths are under `target/remote-evidence/mind/`.

Reproduce with `scripts/remote.sh run --target x86_64 --case nvidia --timeout 120`.
Regression coverage includes VRAM region bounds/reservations/overlap/exhaustion,
registration wire format, RAM versus VRAM descriptors, frame patterns and
padding, interlocks, notifier states and strict host presentation validation.
Run `scripts/remote.sh host-test --target x86_64 --case nvidia` and
`python3 scripts/test-vfio-gpu.py` (18 validator tests).

Final code verification after removing temporary diagnostics: both native cycles
and all host validators passed in `target/remote-evidence/mind/run.elpUxKBq/`;
host regressions passed in `target/remote-evidence/mind/run.aSOrkDHH/`.

UI upload preparation: C7B5 now encodes bounded virtual pitched rectangles with
independent source/destination stride and an optional final semaphore/IRQ.
The native round-trip uses that encoder in 256×256-byte multi-line mode;
both full cycles passed in `target/remote-evidence/mind/run.k2RMTY9A/`.
Host tests passed in `run.vjZ0ShKf`, including unequal strides, untouched padding,
64-bit addresses and invalid/overlapping extents. This proves the copy command
path, not UI integration or frame-rate performance.

Full-frame GPU VA preparation: the GMMU builder now sizes sparse leaf tables for
ordered mappings within a 512 MiB directory, validating before mutation. Host
coverage walks every page of a 4K image and checks adjacent/unmapped guards;
`target/remote-evidence/mind/run.VY0nRPta/` passed. The native CE input now straddles
a 2 MiB leaf-table boundary while the command buffer and VRAM stay in a separate
region. Two complete hardware cycles, including intentional fault recovery,
passed in `target/remote-evidence/mind/run.6rEczx3c/`. This is address-translation
coverage, not a 4K rendering or throughput claim.

Dual-output fallback: EDID decoding now recognizes explicitly advertised
progressive CTA VICs in addition to detailed timings. The mode selector checks
both lists against the detected link limit; it never invents a monitor mode.
Two native cycles passed with 1920×1280@60 and CTA 1920×1080@60 on independent
heads/windows: `target/remote-evidence/mind/run.x5Pne2wn/`. The user confirmed
seeing the patterns on both monitors before changing the second cable. Parser
and selection regressions passed in `run.nCBpiOPQ`. This does not establish
continuous UI frame rate or mixed-refresh scheduling. Original EDID discovery
and raw capture remain in `run.HZftboMU` and `run.occehGYn` respectively.

Display command submission now reserves GET-proven free ring spans and publishes
JUMP-to-zero before the new head PUT, without a per-batch empty-channel wait.
Ring completion accepts old-tail GET values and zero; the linear probe wait
retains its stricter bounds. Exhaustive reservation and wrap-wait regression
checks passed in `run.uIylcx22`. Two native cycles in `run.FfEMi2FP` passed after
80 × 128-byte NOP batches per core/window channel, followed by real frame
updates and teardown on both outputs. Reports are under ignored
`target/remote-evidence/mind/`; reproduce with the normal NVIDIA host-test and
run commands above. This verifies reusable command submission, not UI FPS.

Independent window presentation uses non-tearing interval-one updates without
core or other-window interlocks. The native regression now performs 48 updates
per output while the other outputs receive no commands, alternating two notifier
slots and checking fresh increasing GPU timestamps. Two cycles passed in
`run.pf4G3mZr`; command-validation tests passed in `run.s6EkvUSl`.
The preceding failures (`run.xC8wNJJN`, `run.m5B2oe9b`) are retained: a second
identical update to the same notifier address was consumed with the channel idle
but emitted no new notification. This test re-presents immutable content; it is
not a measurement of UI rendering throughput or input latency.

A scoped NVIDIA `Display` adapter now accepts real scene `Frame`/`Image` inputs,
stages RGBA/BGRA into pitched scanout storage, uploads the inactive VRAM buffer,
and returns after its independent presentation notification. The native test
checks invalid and empty damage, copy accounting and release of the input Image;
CPU tests cover format conversion and untouched pitch padding. Two cycles passed
in `run.5U7tZyEL`; host tests passed in `run.C7bXDIWL`.
This correctness path performs a full CPU staging copy plus a PRAMIN upload and
readback, and waits for presentation. It is not the final 60 FPS transport and
is not yet retained beyond the probe or connected to the shell. NVIDIA tests
now use the existing owned 32 MiB heap growth path: the earlier 8 MiB bootstrap
heap could not allocate a full frame (`run.QCIoYFIU`, fatal-allocation RIP retained
in failure-state.json). `run.wPmiVMzo` retains the notifier-slot handoff failure
fixed before the passing run. All reports remain under ignored remote evidence.

`nvidia-retained` is an explicit, separate regression case. `prepare` returns a
live `Display` backed by authentic retained Device/Domain owners, GSP buffers,
queues, command rings and scanout allocations. The boot caller then presents two
Images and proves their source ownership is returned. It keeps all DMA owners
live until VM exit; this case does not claim orderly GSP shutdown or UI/FPS.
It initially scans black buffers and exposes the first discovered output to the
single-output Display interface. Other outputs and their allocations stay owned.
Reproduce: `scripts/remote.sh run --target x86_64 --case nvidia-retained --timeout 120`.
Two cycles passed in `run.Dfiy8uNH`; host checks passed in `run.3xtP8k8n` and all
19 VFIO validator tests passed. The original `nvidia` case also passed two cycles
in `run.Kb6WFQjO`, including its full teardown. Reports are under ignored
`target/remote-evidence/mind/`. UI/input integration, asynchronous firmware-event
handling, fast DMA uploads and orderly shutdown of the retained session remain
outstanding; a dropped published DMA buffer is quarantined, never freed live.

The explicit `browser-nvidia` profile now routes the real C++ browser/shell to
the retained NVIDIA Display, with separate root-only DMA admission for virtio
network and input. Its cross-build passed in `spark-2/run.OlPYy4HK`. The native
harness verifies the distinct launch contract, QEMU/firmware/EFI pins and closed
boot file set, creates fresh HTTPS boot inputs, and runs two finite VM cycles.
Use `scripts/remote.sh build --target x86_64 --case browser-nvidia` with the
authenticated browser candidate and shell inputs, transfer its FAT directory
to Mind, then run:

```sh
ALUMINOS_VFIO_ESP=/home/crab/Projects/AluminOS-build/target/nvidia/browser-ui-fat \
  scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout 100
```

Both startup cycles passed in `mind/run.CujiQlrv`; host checks, including 23
VFIO tests, passed in `mind/run.8xtB1XT7`. The validator requires real shell
startup, matching nonuniform shell-overlay composition samples, and a later
completed Display presentation. This is not a physical appearance or input/FPS
oracle. The first failed run `mind/run.kwMnVbg3` is retained: its validator
incorrectly looked for the shell as a window body instead of the overlay; the
corrected validator passes on its saved serial evidence. All run archives are
under ignored `target/remote-evidence/`.

At this first shell integration, only the primary output carried the UI;
full-frame PRAMIN write/readback blocked the owner loop for seconds
(observed slow-pump intervals around 9–18 s), and the initial browser navigation
failed with `Network(Device(Protocol))`. Startup success does not accept that
network failure as correct behavior. CE uploads, network diagnosis, actual
input interaction, visual inspection, sustained frame/latency measurements and
orderly retained-driver shutdown remain required.

Retained display uploads now use an owned persistent C56F/C7B5 CE channel and
external GMMU mappings. Pixel conversion writes directly into owned DMA RAM
(one driver CPU copy), then CE copies into the inactive VRAM surface. Matching
monotonic fences and an empty GPFIFO gate buffer/command reuse; errors poison
the channel and retain backing. The ordinary UI checks its first upload by a
full CE VRAM-to-RAM readback; subsequent uploads omit this verification copy.
The finite retained regression checks every upload and changes a small pixel
without flashing the screen. It now performs 1026 full-frame transfers and
readbacks, exercising two wraps of the 512-entry GPFIFO.

Two cycles passed in `mind/run.Hu6BWwAP`; host regressions passed in
`mind/run.wp3LgZst`. Reproduce with `scripts/remote.sh run --target x86_64
--case nvidia-retained --timeout 300`. At 1920×1280, CE transfer plus full
verification averaged about 9.4 ms, with maxima about 31 ms; these exclude CPU
pixel staging and display presentation and are not FPS evidence. Actual shell
startup passed twice in `mind/run.SyuZDSUy` using the cross-build in
`spark-2/run.i3ebc7dc`. Driver CPU copy accounting is now 9,830,400 bytes per
full UI frame. The earlier multi-second pump stalls did not recur in these
startup runs, but initial navigation still failed with `Network(Device(Protocol))`.
Input, visual appearance, sustained UI frame distributions, asynchronous
completion and orderly shutdown remain outstanding. Raw logs and failed build
`mind/run.pe9LpTo6` remain in ignored remote evidence.

The NVIDIA browser profile now uses the existing authenticated desktop QEMU
8.2.2/input build, with private pinned ROM and libslirp snapshots. The host
QEMU 11.1.3 returned a zero modern RX `num_buffers`; the guest correctly
rejected it. No guest network quirk was introduced. Initial navigation now
requires successful headers, body and completion, and the harness injects
normalized tablet motion plus Shift press/release, requiring completed UI
dispatch and a subsequent presentation. Deduplicated shell pixel observations
remain eligible for retry when the console is busy.

Both 90-second cycles passed in `mind/run.gKVucrvr`, using the build in
`spark-2/run.Jl9MZCR6`; the stricter post-key-release presentation validator also
passes on both saved serial logs. QMP PCI inventory identifies the old QEMU's
DMA-map warnings as exactly the GPU's BAR1/BAR3 peer mappings; RAM or unknown
mapping failures are rejected. These unavailable peer mappings are retained
in `dma-map-limitations.json`, not treated as working peer DMA. The earlier
failed second-cycle shell observation remains in `mind/run.db2csRh4`.
Reproduce with the authenticated ESP and `scripts/remote.sh run --target
x86_64 --case browser-nvidia --timeout 90`. This accepts startup, response
completion and basic input delivery; application interaction, visual UI
correctness, sustained frame/latency distributions and orderly shutdown are
still outstanding.

Active presentation now owns a renewable firmware performance request through
its retained GSP queue. The R615 MIT `PERF_BOOST_SET_2X` request lasts two
seconds and is renewed after one second only when presenting; idle periods
stop renewal. Firmware selects clocks and continues enforcing its limits.
Failed RPCs poison this control owner rather than reusing uncertain queue
state. This is not a hardcoded GPU clock or an infinite boost.

The bounded UX trace now records staging, upload, submission and observed
presentation completion, keeping the GPU notifier timestamp in its own clock
domain. Upload measurements separately retain queue, fence, drain and
verification costs. The browser harness saves raw ring snapshots/events and
`scanout-timing.json`; missing sequences, dropped observations and incomplete
frames are explicit. Firmware-request latency is reported separately from the
frame path and must be included when evaluating end-to-end latency.

Two 70-second browser cycles passed in `mind/run.a65qqUaC` with build
`spark-2/run.f5jck8wU`. Each contains 12 complete measured frames without lost
observations. Ordinary CE fence waits were about 4.42 ms; the preceding
unboosted measurements (`mind/run.rz1g39wJ`) were about 18.23 ms, with queue
service only tens of microseconds. Renewal/wakeup RPCs reached 10.5 ms, so
these startup samples do not prove sustained 60 FPS or acceptable input
latency. Host checks including bounded demand/clock regression tests passed
in `mind/run.9sDrFUwy`; trace decoder and timing regressions also run through
the NVIDIA host-test entry point. Raw baseline and optimized runs remain in
ignored `target/remote-evidence/`; no unfavorable samples are excluded.
The retained hardware regression also passed both cycles in
`mind/run.q9zOEyn3`: 1026 full-frame CE transfers and verified VRAM readbacks
per cycle, including two FIFO wraps and repeated performance renewals. Maximum
transfer/readback/compare time was 9.17 ms; this excludes staging, performance
requests and presentation waits. Reproduce with `scripts/remote.sh run
--target x86_64 --case nvidia-retained --timeout 300`.

Immutable-image staging now converts pitched rows directly, avoiding the
per-pixel packed-word round trip and destination division. Both pixel formats,
nontrivial source stride/cropping, untouched padding and rejection before writes
are covered by host regressions (`mind/run.KFG8n1hb`). The browser harness now
drags a real window using its published geometry, requires repeated presented
position changes and return to origin, and retains input pacing receipts.
It also captures owned CPU staging bytes after pausing a completed presentation;
this is a source-frame observation, not a physical-monitor screenshot.

The two cycles in `mind/run.RpWUMFD0` (build `spark-2/run.NAMsSs00`) each sent
360 motion samples over six seconds without missed host periods. Staging p50
was about 0.71 ms; 230 and 279 presentations covered the movement intervals.
Both runs still contained 33.33 ms frame intervals, so sustained 60 FPS remains
unaccepted. Trace observations were complete. Source captures were inspected:
the actual shell, browser page and returned window are visible; the Google
logo overlaps its search field in the source image, so webpage rendering
correctness is not asserted. Raw source bytes, descriptors, trace rings, frame
measurements and input receipts remain in the ignored run archives.

The earlier quarter-width drag hit the browser address field, not the move
region. `mind/run.0av7VxEu` passes startup only; saved revalidation rejects its
window motion. `mind/run.c6aKEt7f` retains the explicit motion-validation failure
and source capture. The corrected baseline `mind/run.4uC5CLGb` proved movement
before the staging optimization. Do not treat cursor-driven presentations or
successful input dispatch alone as proof that a window moved.

The compositor now drains pending input immediately after a productive poll;
empty polls retain the existing interrupted-sleep handling and 4 ms idle delay.
Native preemption still bounds service. Task-switch tracing in the NVIDIA test
profile exposed a redundant handoff after presentation: a deferred preemption
already ran the browser owner, then the unconditional sleep gave it another
5 ms quantum before input was polled. Explicitly yielding after productive
polls did not fix that behavior (`mind/run.84nV24uJ`); the baseline scheduler
observations remain in `mind/run.MyxqB9Fd`.

Build `spark-2/run.QbtAVDZe` and host checks `mind/run.ETEdyMfo` verify the
change, including an executable test of the production C++ compositor loop
and rejection of an always-sleep mutant. Two 120-second browser cycles in
`mind/run.8mo0Wjzl` passed window movement and return-to-origin validation.
Each sent 360 motion samples over six seconds without missed host periods;
the movement intervals contained 331 and 326 presentations, respectively.
Both had 16.67 ms median and 33.33 ms p95/p99/maximum observed intervals.
The first trace is complete; the second lost 143 sequences and one measured
frame, so its whole-run timing distribution is incomplete. These results do
not establish sustained 60 FPS or per-input latency. Source-frame inspection
still shows the existing Google logo/search-field overlap.

The preceding 70-second attempt (`mind/run.QVCsa3Di`) timed out before the
initial external response finished and never started the drag; its evidence
is retained. Reproduce with the authenticated ESP and `scripts/remote.sh run
--target x86_64 --case browser-nvidia --timeout 120`. Raw trace rings, receipts,
source captures and outcomes remain under `target/remote-evidence/`.
The user additionally confirmed physical output on both monitors; this does
not by itself validate UI correctness, dual-output animation or refresh rate.

Pending absolute-only reports from one physical device now form one routing
batch. Axis order is retained; the seat applies the last pending coordinates.
Buttons, keys, scrolling, resynchronization, mixed reports and device boundaries
prevent merging. This avoids repeatedly preparing window geometry and shell
regions for positions that cannot be presented between reports. Regression
coverage checks transition boundaries and compares the final rendered pixels,
drag endpoint and released capture against sequential routing. The browser
NVIDIA host suite now includes the browser-input tests.

The hardware interaction workload now moves the real window for 30 seconds,
with 120 input samples/s and a one-second motion cycle. These are workload
parameters, not a requested display mode. Receipts retain late/missed host
periods. Motion inspection rejects missing trace sequences inside its measured
interval and records the exact presentation sequence bounds; record contention
and whole-run loss remain separately reported in `scanout-timing.json`.
The baseline `mind/run.3nVc1PcZ` passed both cycles with complete traces,
1568/1494 active presentations and 33.33 ms p95/p99 intervals. Host pacing
missed 3/14 periods; these runs are retained, not treated as ideal input timing.

The merged-motion build `spark-2/run.CLhIoK09` passed both 180-second cycles
in `mind/run.WfQASNKf`; host checks passed in `mind/run.h2X2w06m`.
Each cycle contains about 29.98 seconds of measured window motion, with
1767/1784 presentations. Both p95 intervals are 16.67 ms; p99 is 33.33/16.67 ms,
and both maxima remain 33.33 ms. Both whole-run traces are complete with no
dropped records. Host pacing missed 15/6 periods, retained in the receipts.
Saved revalidation uses the final sequence-bound inspector. The source-frame
capture still shows the shell/browser and existing logo overlap; it is not a
physical screenshot or a claim of correct page rendering. Stable 60 FPS,
per-input latency, longer stress and orderly firmware shutdown remain open.
Reproduce with the authenticated ESP and `scripts/remote.sh run --target
x86_64 --case browser-nvidia --timeout 180`; all raw data and revalidation
remain under ignored `target/remote-evidence/`.

GSP queue exchanges now transfer the declared single-slot packet length,
rounded to the existing 16-bit DMA access width. A short performance request
is 104 bytes. Queue indices still advance by a full slot and publication
barriers remain in place. Responses read the header first, reject lengths
outside 56..4096 before accessing the payload, and leave the local unused tail
zeroed. Wire identity/status validation still precedes accepting an RPC.
Regressions cover short/odd/full lengths, stale tails on slot reuse, invalid
lengths and access failure. This reduces redundant copying; it does not remove
the synchronous firmware wait or establish a frame-rate improvement.

Build `spark-2/run.m7OWi5o3` and host checks `mind/run.2o25zLaJ` passed.
Both 180-second UI cycles passed in `mind/run.0IyGJwb3` with complete traces
and 1738/1736 active presentations in about 29.98 seconds. Both retain
16.67 ms p95 and 33.33 ms p99/maximum intervals; no FPS improvement is claimed.
Firmware-request medians were 2.86/5.48 ms, with maxima around 10 ms, so
waiting on firmware still needs attention. Host input pacing missed 13/14
periods. Source capture was inspected and retains the existing page-rendering
limitation. Reproduce with the authenticated ESP and the same browser command
above; raw observations remain in the ignored run archive.
The native retained regression also passed both cycles in `mind/run.dFhGuXxn`:
1026 CE transfers with 1026 verified readbacks per cycle, including FIFO wraps.
Reproduce with `scripts/remote.sh run --target x86_64 --case nvidia-retained
--timeout 300`. This validates the changed queue transport through native
initialization and retained use, not asynchronous RPC or orderly shutdown.

Performance renewal now separates command publication from reply collection.
An already acknowledged, unexpired lease permits staging/upload/presentation
while GSP processes the renewal; the reply is validated before returning the
presentation call. Cold or expired demand still waits before uploading.
The retained controller owns the pending request and queue, rejects another
request until completion, advances the sequence/lease only after a valid
acknowledgement, and retains backing with a poisoned controller on RPC error.
Queue receive keeps a deadline measured from the original request start.

Trace kind 34 now measures request lifetime through observed acknowledgement,
which can include useful frame work; kind 39 separately measures the blocking
reply collection. These quantities must not be confused. Executable tests
compile the production control methods against injected queue operations,
covering cold/expired acknowledgement, overlapping renewal, duplicate-request
rejection, and unrecoverable send/receive/reply failures. The firmware lease
remains two seconds, with no renewal during idle.

Build `spark-2/run.fMIfwztJ` and host checks `mind/run.TdDj91N7` passed.
The two UI cycles in `mind/run.RvRmOsDy` have complete traces and 31 requests
per cycle with a staged frame inside the request lifetime. Their blocking
reply-collection medians were 5.62/5.73 us; maxima were 9.51/973.78 us.
Cold/non-overlapped requests still reached 10.57 ms. The measured movement
intervals contained 1689/1514 presentations; p95/p99/max remained 33.33 ms,
so this is not evidence of improved FPS or achievement of the goal. Host
input pacing missed 9/16 periods. Source capture was inspected and retains
the known page-rendering issue. Classification and raw observations remain
in the run archive. Both native retained cycles passed in `mind/run.s44G18iv`,
with 1026 verified CE readbacks each. Reproduction commands are unchanged.

The preceding VFIO measurements left CPU placement unrestricted. A read-only
host inventory found heterogeneous maximum CPU frequencies (5.1/4.4/2.5 GHz)
and the powersave governor. Raw inventory is retained under
`target/a2000-research/mind-cpu-{topology,governor}-overlap.*`. This does not
identify the actual core/frequency of past samples; cross-run FPS differences
cannot be attributed solely to driver changes. Controlled owned-QEMU thread
placement and recorded affinity are needed for subsequent comparisons.

VFIO runs accept the existing `scripts/remote.sh --pinning vCPU-list:emulator`
option. Placement uses QMP thread identities from a stopped, owned QEMU and
records the executable, process start time, original masks, CPU topology and
applied masks. Browser measurement admits helpers created during boot while
stopped immediately before the drag, using the original owned-process record;
final masks must still match. No host-wide governor or affinity is changed.
The initial attempt `mind/run.Xiw0NvC6` correctly rejected a late helper which
inherited the vCPU core. `mind/run.hFrDUF7I` retains a failed readmission against
the already restricted main-thread mask; readmission now verifies and uses the
original record. These failures are not accepted performance samples.

Owned composition frames can retain a proof of opacity after an opaque solid
covers the rendered region. Source-over preserves that proof; cleared damage
requires fresh coverage, and mutable byte access revokes it. Freeze can then
avoid a full pixel scan without trusting arbitrary incoming pixels. Pixel
oracle, clipping, damage, both channel formats and mutation tests cover this.
The input trace also brackets synchronous seat routing, composition and return
from presentation. `input-latency.json` correlates the transaction to its actual
scanout and reports guest poll-to-observed-scanout latency. It excludes deferred
DOM handling, input arrival before guest polling and physical panel response.

Controlled opacity-proof validation: build `spark-2/run.3Qv2sJEA`, host suite
`mind/run.6tCwBWWb`, hardware `mind/run.gwwiI6dV` (two 180 s cycles, each
with 30 s of real window dragging, `--pinning 0:1`). Both outcomes, final
thread placement and full trace observation passed. Active presentation counts
were 1788/1791; p99 intervals were 16.668/16.667 ms, but maxima remained
33.333 ms. Host injection missed 1/0 periods. Input poll-to-observed-scanout
p99 was 15.914/15.918 ms, maximum 32.521/32.472 ms; these are synchronous
seat measurements, not end-to-end DOM or panel latency. Median preparation
between composition and staging was below 1 us. The staging copy and CE
transfer remain, with median durations about 0.73 and 4.44 ms respectively.

The unchanged baseline image on the same placement (`mind/run.AQtmhC1M`)
produced 1789/1483 active presentations and also had 33.333 ms maxima; its
cycle variance prevents attributing a precise FPS gain to opacity caching.
Stable 60 FPS, continuous application animation, simultaneous interactive
outputs and orderly firmware shutdown remain open. The captured staging
image contains the real shell/browser; the existing Google logo/search-field
overlap remains visible. User observation confirms physical image on both
screens, not a measured refresh rate or independent UI on both outputs.

Raw artifacts are in `target/remote-evidence/mind/<run>/logs/`; the final
hardware invocation is `run-1793671108014340778-186196`. The earlier candidate
`mind/run.wUO00nc8` was deliberately stopped after finding a stale-opacity-proof
risk on interrupted repaint. The final implementation revokes proof before
mutation and includes an unwind regression test; the stopped run is retained
and is not an accepted performance sample. Reproduce with the browser build
and run commands above, adding `--pinning 0:1 --timeout 180` to the run.

The compositor now adopts all ready view images, accumulates their scene damage,
and performs one composition and scanout for that snapshot. Single-publication
callers retain their previous render behavior. Acknowledgements follow successful
presentation; rejected/stale images do not trigger it. Executable production-method
tests cover ordering and failure, and desktop pixel tests compare batched updates
against sequential and full composition.

Build `spark-2/run.uUsxGnCx`, host suite `mind/run.FKkKXys0`, and hardware
`mind/run.7i6loh3R` validated two 300 s cycles with 240 s window interaction each.
Both outcomes and final affinity passed, with complete traces. Each cycle contains
a shared scanout acknowledgement for views 3 and 2. Captured output still shows the
real shell/browser and the existing Google logo/search overlap. Active presentation
counts were 14167/13684; p99 was 33.333 ms, maxima 66.665/49.999 ms. This establishes
batch correctness, not stable 60 FPS or a measured throughput gain.

The matching long baseline `mind/run.6Jcakv20` had 14171/13344 presentations and
49.999 ms maxima. Host injection missed 404/307 periods in the baseline and 413/341
in the batched run. All 179/164 baseline injection gaps over two input periods
contained a trace read; decoding/event serialization shares the injection loop.
These measurements retain observer interference. Raw traces remain under
`target/remote-evidence/mind/<run>/logs/`; correlation and byte-identical offline
replay are retained under `target/a2000-research/`. A separate deferred-decoding
hardware check is required before interpreting remaining pacing tails.

Deferred trace collection was validated on the same image in
`mind/run.C1hWWHb1` (host suite `mind/run.WkAQ0MSE`): both cycles completed
240 s of real window motion, each with all 28800 host input samples and zero
missed injection periods. Trace observation and final affinity were complete.
Active presentation counts were 13834/14329; p99 intervals were 33.332/16.667 ms,
maxima 33.337/33.333 ms (GPU deltas at most 33.333 ms in both). Thus removing
observer serialization gaps does not establish stable 60 FPS. Synchronous input
poll-to-observed-scanout p99 was 25.490/15.986 ms, maxima 30.763/32.518 ms.
Of 563/70 long input-driven frames, 540/53 began input processing at least 5 ms
after the preceding presentation; every long frame submitted its display command
more than 16 ms after that presentation. This points to delayed compositor
service as the dominant remaining contributor, not a proven exclusive cause.
Per-frame attribution remains in
`target/a2000-research/deferred-long-frame-attribution.json`.

Reproduce the sustained scenario with `ALUMINOS_VFIO_DRAG_SECONDS=240` and
`--timeout 300`, retaining the authenticated ESP and `--pinning 0:1` settings.
The collector keeps timed raw ring captures during interaction, then decodes them
after stop. Regression tests cover replay equivalence, identity revalidation,
corruption, torn records, wrap gaps and dropped-event counters. Both prior long
baseline traces replayed byte-identically (342983/331452 events).

The first ordinary-page animation run (`mind/run.S2kKN2WE`, invocation
`run-1793674739199412505-194123`) navigated through keyboard input to the owned
`/browser-progress` fixture and observed real rAF marks. It is a failed run:
final source capture correctly rejected frame 5656, which was paused after
staging but before completed presentation. No relaxed capture acceptance was
introduced. Offline analysis of the complete 60 s interaction interval found
7200 host inputs with no missed periods, 3074 scanouts, and only 387 browser
publications/rAF callbacks. Median publication interval was 116.668 ms, with
maximum 1.750 s. Window movement is therefore not a proxy for browser animation
throughput. Raw evidence and `offline-analysis.json` remain in that cycle's
ignored archive. Continuous animation needs an explicit end-of-workload
quiescence step before a final source capture.

The compositor tick now reports accepted publications as work, while always
polling input; a rendered frame no longer falls through to the idle delay just
because input was absent. The extracted implementation regression covers all
publication/input combinations. Build: `spark-2/run.HB2DymH8`; host suite:
`mind/run.tofvPgRh`. Both VM cycles in `mind/run.rabKbDok` passed their validators,
but the outer command failed with a shell EOF after reporting because its running
script was edited in place. Retain `browser-progress-run.log` under
`target/a2000-research/`; do not count that invocation as a clean command success.
Its 120 s interaction intervals still had 33.33 ms p99; no pacing gain is claimed.

The first keyboard-stop attempt (`mind/run.a64C6R0R`) also failed acceptance:
F7 was delivered to shell view 3, not page view 1. The page kept animating and
there was no stop acknowledgement. The corrected workload focuses the window
interior before sending F7 and requires exactly one page acknowledgement with
no later animation pulses. The actual fixture JavaScript is executed in a host
regression to check that a queued callback cannot paint after stopping.

The center-point retry `mind/run.y5dJQw15` exhausted its shorter 120 s limit
before the drag finished. The 180 s retry `mind/run.ejOrN9QQ` exposed the actual
ordering issue: serial evidence shows F7 dispatched to surface 3 before the
page's click was processed. Host submission order across keyboard and tablet
is not a guest delivery barrier. The workload now waits for the matching page
pointer-release completion before sending F7; a regression rejects missing
acknowledgement and verifies that keyboard input is withheld until it arrives.
All three failed stop attempts are retained; none establishes capture success.

With the delivery barrier, both 180 s cycles passed all validators in
`mind/run.WHKwWaAw` (invocation `run-1793676133018251718-195605`) on the same
productive-tick image. Each exercised 30 s of ordinary page animation during
window motion, acknowledged one stop, and captured a completed source frame.
The captures show the real shell and owned HTTPS page; they are CPU source
captures, not photographs. Browser publications were 216/134 over about 29.98 s;
p99 publication intervals were 533.308/1016.638 ms, maxima 783.333/1133.294 ms.
Overall presentations were 1514/1607, both with p99 33.333 ms. These results
explicitly fail the stable-60 goal despite successful correctness validation.
Reproduce with `ALUMINOS_VFIO_BROWSER_ANIMATION=1`,
`ALUMINOS_VFIO_DRAG_SECONDS=30`, the authenticated ESP, `--pinning 0:1` and
`--timeout 180`. Raw traces, source captures and separate browser/scanout timing
summaries remain in the ignored report archive. Physical output on both monitors
was separately confirmed by the user; the secondary remains static in this test.

CE upload and window presentation now retain their in-flight state across
bounded completion polls. Staging cannot be borrowed until both the matching CE
fence and empty GPFIFO have been observed. The front surface/serial advance only
after BEGUN and a newer published timestamp; errors poison the affected owner
and retain DMA backing. The synchronous Display adapter drives these polls, so
UI waits are not yet released. Display-command consumption and firmware-control
waits also remain synchronous. This is an ownership boundary for the next
scheduler integration, not a claimed FPS improvement or completed async API.

Build: `spark-2/run.25mmXCKu`; host tests: `mind/run.VtYjx5yJ`. Executable tests
exercise the actual staging/upload and scanout-poll methods with delayed fence,
GET and notifier observations, failure retention, stale timestamps, clock
regression and bounded waits. The initial hardware attempt `mind/run.1c9Gs7Ii`
failed its final source capture during a periodic UI update after the animation
had acknowledged stop. Its retained offline interval analysis has 213 browser
publications and 33.333 ms p99 overall intervals; the run is still failed.
`mind/run.rIH8ITNG` failed before interaction: the server served the owned page,
but no workload rAF mark appeared. Its cause remains unproven. Capture now
retains bounded pause/resume attempts and accepts only a completed source;
malformed source evidence is never retried as an in-flight frame. A source
snapshot is also retained before reporting a workload failure when possible.

`mind/run.uoIt6KyU` obtained a completed source and a complete measured motion
interval, but failed full-trace acceptance: 708 sequences were lost during
ordinary URL typing before interaction. Trace collection now continues between
navigation input packets and during page-focus acknowledgement waits. A bounded
ring regression checks that navigation cannot silently discard observations.
No trace-completeness requirement was weakened. The failed capture, navigation
and observation runs remain available in their original report directories.

The final repeat `mind/run.SDpb4A0d` passed both 180 s cycles on that image;
final host suite `mind/run.ZsxjGn08` passed. Both 30 s interaction intervals
contain 3600 host samples without missed periods, complete traces, acknowledged
animation stop and completed source captures. Active presentations were
1513/1502, p99 33.333 ms in both. Browser publications were 216/226, with p99
433.323/366.670 ms and maxima 717.265/649.974 ms. Stable 60 FPS remains unmet.
The source image shows the real shell and controlled HTTPS document; its small
red viewport marker is part of the fixture. Both captures completed on the
first pause; the retry path is covered by executable host tests. Raw data is in
`target/remote-evidence/mind/run.SDpb4A0d/logs/run-1793678335628365909-200812/`.

The compositor now adopts ready producer images and routes native input before
one render/presentation per tick. Producer and input acknowledgements follow
that shared completion. Executable tests cover combined, producer-only,
input-only, rejected-image and failed-presentation transactions in shell and
non-shell profiles. Input analytics exclude producer-only frames from input
latency and require their completed publication acknowledgement; inconsistent
redraw flags, frame identities and acknowledgement order remain failures.

Build: `spark-2/run.I4CJ3MUZ`; final host suite: `mind/run.1c8iSnid`.
The first attempt, `mind/run.73Kiar0a` / `run-1793679164355944038-202781`,
lost its SSH wrapper and left a partial local report. Recovered remote outcome
failed the old input validator on a producer-only presentation. Raw recovery
is retained in `target/a2000-research/unified-frame-recovered/`; replay with
the corrected validator does not turn that original attempt into a passing run.

The complete repeat `mind/run.Dmg3FEp6` passed both 180 s cycles with 30 s
of page animation and window motion. Traces are complete, captures show the
shell and owned HTTPS document, and stop acknowledgements completed. Active
presentations were 1432/1623, with p99 33.333 ms in both. Browser publications
were 214/109; p99 intervals were 349.995/3450.112 ms and maxima
516.646/3683.183 ms. The second cycle's long browser stalls remain unresolved;
this change establishes shared transactions, not a measured speedup or stable
60 FPS. GPU completion still blocks the UI state owner. Physical output on
both screens was confirmed again by the user; the secondary remains static.
Reproduce with the same animation/drag/pinning command above and the
`unified-frame-fat` ESP. Raw results are under
`target/remote-evidence/mind/run.Dmg3FEp6/logs/run-1793679489482453843-203885/`.

The compositor now submits through Display begin/poll and releases State/IRQ
ownership between polls. PendingOutput retains the frozen composition image,
its layout snapshot and publication/input acknowledgements. Only completion
returns the image to the renderer and emits those acknowledgements. Physical
input is drained into an ordered queue while a frame is pending; latency starts
at its first poll and includes deferred routing. A previous frame's completion
is excluded from the new transaction's presentation. No extra image copy was
introduced. Legacy immediate rendering and direct scanout drain pending output;
firmware control and display-command consumption can still block. The compositor
still sleeps up to 4 ms between idle ticks, so this is not yet IRQ-driven output.

Production-method regressions cover delayed/immediate/error completion, retained
image ownership, captured rather than live layout, exactly-once acknowledgements,
legacy direct-output exclusion, ordered pending input, and overlapping trace
transactions. The host suite also checks the original synchronous adapters.
Build: `spark-2/run.SAvkKmQR`; final host suite: `mind/run.CIDRaJpc`.
The initial run `mind/run.iXFBHZDU` lacked the completion diagnostic required by
startup admission; the diagnostic is now emitted after completion and tested.
The intermediate `mind/run.YrzzFZXb` passed cycle 1 but failed cycle 2 after the
initial Google request reported DnsTimeout. Missing workload-affinity evidence
masked this cause in its final error. Its complete remote data was recovered to
`target/a2000-research/async-compositor-recovered/`; the original SSH-255 report
is preserved. This failed repeat does not establish two-cycle stability.

Final invocation `run-1793681045065400136-210452` passed both 180 s cycles
on the final image, including complete traces, stopped animation and completed
source captures. The local SSH wrapper again returned 255 (`mind/run.ImYqlY1P`),
while the independently checked remote harness continued and produced two
successful cycle outcomes and an aggregate `passed: true`. No VM was restarted
on connection loss. Full terminal evidence is retained in
`target/a2000-research/async-compositor-complete-recovered/`; the original partial
report is unchanged. Reproduce with the preceding animation/drag/pinning flags
and the `async-compositor-complete-fat` ESP.

Active presentations were 958/1018; observed interval p99 was 39.792/39.624 ms.
GPU timestamp deltas had p99 33.333 ms and maxima 50.000 ms. Browser publications
were 947/997, with p99 intervals 45.178/48.646 ms and maxima 69.716/232.527 ms.
Input poll-to-observed-scanout p99 was 61.086/61.566 ms, now including queued
routing but still excluding host/device arrival and deferred DOM handling.
These results do not meet stable 60 FPS or low input latency. The recovered
source image shows the shell and controlled HTTPS document, not a physical
photograph. Completion-triggered wakeup and remaining synchronous paths are
still necessary performance work; orderly firmware shutdown remains pending.

Compositor waits now use their own scheduler token and an event epoch observed
before polling. Input and producer publication notify this token; a concurrent
arrival invalidates the wait predicate. The existing tick ABI returns nonzero
after handling its own wait, avoiding a second userspace sleep. Display exposes
an optional read-only interrupt source and destination; routing/acknowledgement
remain driver-owned. Retained CE submissions request an interrupt, and the
primary dispatcher forwards counter changes to the compositor. Matching fence
and empty GPFIFO are still required before acknowledgement and staging reuse.
No device work executes inside the counter-only interrupt handler. Scanout
completion and firmware work still need further integration; the 4 ms fallback
is retained. IRQ delivery is a wake hint, not a completion guarantee.

The event-only run `mind/run.AxJEAB2q` passed cycle 1 but lost 782 trace records
at startup in cycle 2. Its measured drag interval was complete, but whole-run
acceptance failed. Raw files remain in that report. Capture cadence is now
250 ms instead of 1 s, with deferred parsing during interaction. An executable
8000-record/s ring regression rejects the prior cadence. This observer change
must be considered when comparing timings; completeness checks were not relaxed.
Production-method tests also cover register/MSI ordering, vector-bank boundaries,
source acknowledgement, retained ownership on acknowledgement error, destination
filtering, and IRQ/publication races against foreground observation and waiting.

Build `spark-2/run.mnUZJx07`, host tests `mind/run.mysxL5DC`, and both hardware
cycles in `mind/run.O44mG14u` passed. Each reports actual CE IRQ delivery
(vector 7, initial count 1), complete traces, acknowledged animation stop and a
completed source capture of the shell and controlled HTTPS page. Active frames
were 999/927, with observed interval p99 37.712/39.549 ms and GPU delta p99
33.333 ms. Browser publication p99 was 60.935/51.945 ms, maxima
231.826/126.910 ms. Input poll-to-observed-scanout p99 was 59.069/61.287 ms.
Stable 60 FPS remains unmet; this establishes interrupt integration, not a
claimed overall speedup. Reproduce with the same flags and `compositor-irq-fat`;
raw data is in
`target/remote-evidence/mind/run.O44mG14u/logs/run-1793682339813364798-214134/`.

Retained window updates now request `WRITE_AWAKEN`, preserving interval-one,
non-tearing presentation. The shared MSI route enables the firmware-reported CE
notification and display stall vectors. Display acknowledgement clears only the
owned window's AWAKEN bit, then its interrupt-tree leaf; notifier state and a
new timestamp still gate front-buffer reuse. IRQs remain wake hints, with the
4 ms fallback retained. Other display causes and orderly teardown need further
service work. Tests cover vector validation, exact notifier-mode encoding,
register ordering, foreign-window preservation and acknowledgement failure.

A2000 reports display vector 154 in the UVM-shared subtree, with DEFAULT empty.
The decoder therefore validates display membership in the returned subtree map
instead of assuming a category or hardcoding the vector. Failed bring-up runs
`mind/run.1PuuRc6x`, `mind/run.mtxYXPWi` and `mind/run.OmyTJ2Ah` are retained;
the last contains the precise table diagnostic. Early browser logging was not
available, so table rejection now carries bounded structured error context.

Build `spark-2/run.vndvnmgh`, host tests `mind/run.HYR5R3Wh`, and both 180-second
hardware cycles `mind/run.HE2EsiJF` passed. Both traces are complete (zero missing
or dropped events), with CE delivery and owned display AWAKEN observed. The
shared MSI count does not independently attribute each delivery to display.
The user supplied a physical photo of Ladybird and confirmed animated window
movement on at least one monitor during this run; both screens had previously
been confirmed. Active presentations were 1005/946 over 30 seconds; interval
p99 was 38.719/39.446 ms, GPU delta p99 33.333 ms, and input poll-to-observed
scanout p99 60.923/59.172 ms. Stable 60 FPS remains unmet; no overall speedup
is claimed. Reproduce with the same animation/drag/pinning flags and
`display-awaken-shared-fat`. Raw evidence:
`target/remote-evidence/mind/run.HE2EsiJF/logs/run-1793683801976632855-218826/`.

Current scope clarification: improve the native display architecture and measure
its behavior; do not port Mesa or optimize QEMU/Ladybird in this stage. Stable
60 FPS remains a measured target, not a required outcome at any architectural
cost. Actual UI output, bounded ownership, unnecessary copies/waits and safe
teardown remain the relevant requirements.

A one-frame CPU-preparation experiment was rejected after measuring increased
input age (poll-to-observed-scanout p99 87.178 ms). Its raw run is
`mind/run.7anwVe7D`; the original validator rejected overlapping presentations.
A saved offline correlator instead binds the unique staging operation to its
matching completion and retains gap checks. Its results and the entire reverted
patch are under `target/a2000-research/compositor-prepare-replay/` and
`target/a2000-research/compositor-prepare-experiment.patch`. The run is still
recorded as failed; replay is not represented as full harness acceptance.
The retained working design does not add this prepared-frame queue.

Performance-demand renewal at frame completion now observes at most one GSP
response slot per poll and yields when empty. The completed scanout remains
owned until the matching firmware response passes validation. Clock regression,
a five-second deadline, a finite observation budget and transport/reply errors
poison the owner without admitting another request or frame. Bootstrap's
synchronous receive shares the same slot-reading operation. Cold/expired demand
still has a synchronous adapter and needs a separate admission phase. The
`performance-wait` measurement now sums CPU time inside response polls rather
than including scheduler time between polls; lease elapsed time remains separate.

Renewal polling verification: build `spark-2/run.gnviNMYx`, host tests
`mind/run.Rex8X9TA`, and both 180-second hardware cycles `mind/run.kEby3cTk`
passed. Traces have zero missing/dropped records; the completed source capture
shows the shell and controlled HTTPS page (CPU source, not a panel photo).
Active presentations were 998/931, observed interval p99 38.087/39.581 ms,
and input poll-to-observed-scanout p99 60.519/60.993 ms. No overall speedup
is claimed. Reproduce with the same animation/drag/pinning flags and
`firmware-poll-fat`; full evidence is under
`target/remote-evidence/mind/run.kEby3cTk/logs/run-1793685636314535513-222625/`.

Cold/expired performance demand now has an explicit asynchronous admission
state. `begin_present` submits the demand and retains the immutable Image plus
damage descriptors, returning Pending without upload or firmware waiting.
`poll_present` observes the reply and starts the upload once; the ordinary
live-lease path still overlaps renewal with the existing presentation. A failed
submission leaves a terminal owner, and a failed admission retains the source
without admitting another frame. Synchronous adapters remain available to
explicitly synchronous callers. Production-method tests cover delayed admission,
source retention on error, exactly-once upload, and repeated-submission rejection.
There is still only one outstanding presentation, with no added pixel copy or
prepared-successor queue.

Admission run `mind/run.6Tbjsojf` failed whole-trace acceptance: a startup burst
published 5148 records between snapshots 257 ms apart, overrunning the 4096-slot
ring by 1052. The later drag interval was complete, but does not rescue the full
run. Its raw artifacts remain retained. The observer ring now has 16384 slots;
250 ms capture cadence is unchanged, archived 4096-slot captures remain readable,
and a 24000-event/s executable regression exercises wrap and complete capture.
Gap, torn-record and contention checks remain enforced. The larger snapshot
size is an observer change and must be considered in performance comparisons.

Admission verification: build `spark-2/run.71DsiuMt`, host tests
`mind/run.CaAQ8Rm3`, and both 180-second cycles `mind/run.rICSJiZU` passed.
Both traces are complete, with zero dropped or missing records. The completed
CPU-source image shows the shell and controlled HTTPS page. Active presentations
were 972/940; observed interval p99 was 39.373/39.573 ms and input
poll-to-observed-scanout p99 was 61.229/61.651 ms. This verifies asynchronous
admission and correctness, not a whole-interface speedup. Reproduce with the
same animation/drag/pinning flags and `firmware-admission-trace-fat`; raw files:
`target/remote-evidence/mind/run.rICSJiZU/logs/run-1793686627935543843-225815/`.

Retained display teardown now consumes its owner. It drains a pending frame and
firmware renewal, blanks every discovered window, disables the routed outputs,
frees RM objects, unbinds the external page-table root and masks MSI. Firmware
suspend, RestoreBoot, unload, requester FLR, fresh GFW completion and removal of
the old sysmem-flush pointer must all succeed before any DMA backing is reclaimed.
Errors retain published allocations in quarantine and report the failing phase.
This is a driver lifecycle operation; the running shell still owns its display
until VM termination and does not yet expose a system-shutdown action.

The retained hardware case now requires this teardown after 1026 verified
uploads/readbacks, with one additional presentation still pending at entry.
It also requires release of that pending source before success. Production-method
regressions cover serialized teardown requests, failure poisoning, sequence
exhaustion, delayed timestamp publication and rejection of stale/unreadable
notifiers. The host validator rejects missing, duplicate, misordered or invalid
shutdown receipts.

The initial teardown runs `mind/run.rn9XZEjA`, `mind/run.SBILUWwn` and
`mind/run.8F8iicte` are retained as failures. A boolean completion value was
incorrectly passed to the aligned progress-wait helper; the timestamp regression
now executes the actual helper call and catches this error. The first two-cycle
idle teardown success is `mind/run.JJCch89P`. No failed outcome was rewritten.

Pending-frame teardown passed both hardware cycles in `mind/run.SA2AZEu9`;
each released the source and reclaimed 32 DMA buffers / 106602496 bytes after
verified unload, reset and DMA disable. Raw evidence:
`target/remote-evidence/mind/run.SA2AZEu9/logs/run-1793688305504005460-227338/`.
Reproduce with `scripts/remote.sh run --target x86_64 --case nvidia-retained
--pinning 0:1 --timeout 180`. Final host tests passed in `mind/run.b5LlLL7G`;
the browser image built in `spark-2/run.d2AWTOFX`.

UI verification `mind/run.6Ku3yrPr` passed cycle 1 but rejected cycle 2 for four
writer-contention drops (no missing captured sequence numbers). Its failed
outcome remains intact. On one vCPU, local IRQ/task preemption can interrupt the
trace writer while it owns WRITER. The recorder now uses the existing short,
allocation-free local interrupt guard through publication and writer release;
other-CPU contention still drops rather than spins. A production-recorder test
models deferred interrupt delivery and requires two ordered complete records,
correct revision publication and no drops. This is an observer change, so its
timing impact must be considered when comparing runs. No completeness gate was
relaxed.

Final observer-aware verification: browser build `spark-2/run.Mpgk86IP`, host
tests `mind/run.DdtFc5AC`, and both 180-second UI cycles `mind/run.3zy4eUSq`
passed. Both full traces have zero missing/dropped records. The completed
CPU-source capture was inspected and shows the shell and controlled HTTPS page;
it is not a physical-panel photograph. Active presentations were 987/934 in
approximately 30 seconds (31–33 unique UI updates/s), with observed interval
p99 38.540/40.506 ms and input poll-to-observed-scanout p99 60.428/60.995 ms.
This does not establish 60 FPS or a whole-interface speedup. Raw evidence:
`target/remote-evidence/mind/run.3zy4eUSq/logs/run-1793689096496654686-230958/`.
Reproduce using the existing browser animation/30-second drag/pinning command
with `retained-shutdown-observer-fat`. CPU composition, one CPU staging copy
and a CE upload remain; Mesa/GPU composition and QEMU/Ladybird optimization
are outside the user's current scope.

The next goal is native Mesa NVK/Vulkan, before desktop GPU composition or
Ladybird integration. Mesa 26.2.6 is the initial source candidate (official archive
SHA256 `b9436b3e1a8be76fbd4823dc884f90596ab7c6ac5e1867a305e66ffccfb31a92`).
Its `nvkmd` boundary separates memory, VA, execution and sync operations; native
AluminOS implementations must replace platform operations rather than emulate
Nouveau DRM. NVK's contiguous memory arenas reserve up to 4 GiB of VA.
The user clarified that permissive BSD/Apache library dependencies are allowed;
retain source attribution, license texts and required notices. GPL code may be
consulted as reference but is not to be copied/ported into this implementation.

The GPU page-table builder now covers 49-bit VA with allocation-free planning
of populated prefixes; empty arena gaps allocate no tables. Physical DMA remains
bounded independently. CE data/semaphore methods use their 49-bit address fields,
while GPFIFO command pointers retain their 40-bit limit. The native round-trip
probe now places RAM data above bit 47 with nonzero upper directory indices;
it still crosses a leaf boundary and preserves the unmapped-input recovery test.
Host checks passed in `mind/run.bDUvJRra`, and both complete hardware cycles
passed in `mind/run.IKsZtSu0`, including copy/readback, fault recovery and unload.
Reproduce: `scripts/remote.sh run --target x86_64 --case nvidia --timeout 120`.
Raw evidence: `target/remote-evidence/mind/run.IKsZtSu0/logs/run-1793691969725194032-232847/`.
This is GPU backend progress, not yet NVK execution or Vulkan rendering.


Native GR submission now allocates coherent context storage from firmware-reported
sizes/alignment, maps it into the owned VA space, and initializes/promotes it via
GSP. Root replacement occurs with no live channels and explicitly invalidates
translations. Both C797 graphics (subchannel 0) and C7C0 compute (subchannel 1)
release a system-visible semaphore; data/guard checks and teardown are required.
Context storage and page tables remain owned until final firmware unload/FLR.
The bounded control transport also supports continuation records, covered by
malformed/sequence/length tests; its multi-record success path is not yet hardware
validated (the context-size query used here is a single record).

Both full hardware cycles passed in `mind/run.dcHnIoHb`, including host validators
and `outcome.json`, using the native reproduction command above. Raw data:
`target/remote-evidence/mind/run.dcHnIoHb/logs/run-1793694515721388541-238980/`.
Failed experiments remain in `target/nvk-port/` and their linked remote reports.
This verifies engine submission and context ownership, not shader dispatch,
Vulkan rendering, resource sharing, or GPU image presentation through NVK.

Mesa's initial Rust portability layer is built by the normal NVIDIA host-check
path (`scripts/remote.sh host-test --target x86_64 --case nvidia`). The source
archive is SHA256-pinned in `toolchains/mesa/sources.json`; generated copies,
upstream notices, per-file source hashes and the target rlib stay in the runner's
ignored `target/mesa/rust-core/`. Adaptation is limited to explicit core/alloc
imports; unhandled `std` services are rejected instead of silently stubbed.
Seven upstream modules (bitview, bitset, as_slice, depth_first_search,
lower_bounded, smallvec, vec_pair) now compile for `x86_64-unknown-none` without
`std`. In `mind/run.0aMfvGLE`, 23 upstream tests plus a cross-word GPU bitfield
regression passed, as did four preparation/adaptation tests and the existing
NVIDIA host suite. This is compiler-library portability only: full NAK/NIR,
its runtime services, the native nvkmd backend and Vulkan rendering remain.

The core/alloc build now also covers CFG, dataflow, enum_as_u8 and NAK's
union_find (11 modules, 47 passing tests). HashMap uses the already repository-
pinned hashbrown 0.15.5 with no default features; callers retain their explicit
BuildHasher. Both upstream library licenses remain beside its extracted source.
Host-only test randomness stays outside the guest build.

The same remote host-check now builds `mesa_clc` and `vtn_bindgen2` incrementally
under `target/mesa/host-build/`. An original OpenCL library fixture must compile
to SPIR-V, pass `spirv-val`, generate its named NIR binding, and compile that
binding as C++ with Mesa's own build flags. This chain and the full host suite
passed in `mind/run.txy9RthC`; outputs remain in the runner's ignored
`target/mesa/host-generator-test/`. These are host build tools and a native
compiler-utilities rlib, not a target NAK library or an installed Vulkan ICD.

The host check also builds the full upstream NAK Rust test executable and its
NIR/NVIDIA bindings in `target/mesa/nak-host-build/`, with pinned bindgen/cbindgen
and upstream-hash-verified Rust wraps. `mind/run.wYn8yIqS` passed all nine default
NAK tests; upstream hardware/nvdisasm tests remain excluded (53 filtered out).
Reproduce with `scripts/remote.sh host-test --target x86_64 --case nvidia`.
The Linux winsys dependencies here belong only to the host reference build;
this does not establish a target NAK build or hardware Vulkan rendering.

The complete Rust `compiler` crate (including NIR wrappers, float16, memstream
and instruction printing) now has a `no_std` host build. A narrow native error
adapter captures errno through the selected C runtime; it does not assume a
Rust std implementation or a platform-specific TLS accessor. Bindings are
regenerated with `bindgen --use-core`, retaining layout assertions.
`mind/run.Xh8KETLW` passed 43 upstream compiler tests plus three native stream
regressions (errno, invalid seek, growth/seek/reset/lossy UTF-8), alongside the
existing suite. Reproduction is the same NVIDIA host-test command; generated
files stay in `target/mesa/compiler-no-std-host/`. This uses the host C ABI:
AluminOS SDK bindings and C libraries, the rest of NAK and target execution
remain unverified.

NAK's production Rust modules for SM75+ now compile as a `no_std` host rlib,
including register allocation, scheduling and instruction encoding. Generated
proc-macro expressions use core, hashbrown supplies collections around the
unchanged rustc-hash algorithm, and NVIDIA/latency bindings compile without
std. Legacy SM20/32/50 modules are outside the native GSP backend's scope;
`nak_compiler_create` explicitly rejects devices below SM75. In particular,
this avoids importing the SM30 latency file that lacks a per-file license notice.
Upstream source and notices remain intact in the pinned source extraction.

Native debug flags are configured explicitly and freeze on first use. Diagnostic
output and the unwind boundary are required platform hooks, not silent stubs;
only the test binary links host implementations. The graph diagnostic accepts
a caller-owned fmt sink instead of writing a fixed /tmp path. The target still
needs its own C ABI/libraries, logger and qualified unwind integration before
these objects can be linked into AluminOS. `mind/run.C4nwT16E` passed the normal
host suite, nine upstream NAK tests and four adapter tests (frozen flags,
panic cleanup/recovery, SM86 admission/legacy rejection and math equivalence).
Reproduce with the NVIDIA host-test command; generated artifacts are under
`target/mesa/nak-no-std-host/`. This is not shader execution or Vulkan rendering.

Native C compiler cross-build is available through
`ALUMINOS_MESA_BUILD=1 scripts/remote.sh build --target x86_64 --case nvidia`.
It uses the existing Spark 2 AluminOS C SDK and target sysroot, with the real
`aluminos` system identity and KMS/DRM disabled. The static compiler build skips
DSO-loader discovery and enables full NIR independently of a Linux winsys.
Only target-libc-defined clock/allocation functions override freestanding
link probes. Host libraries are excluded from pkg-config lookup.

`spark-2/run.Puuh61dr` verified 235 x86_64 ELF members in libnir.a and three in
libcompiler.a, plus required implementation symbols; negative tests reject
mixed/missing architectures and undefined-only symbols. The normal diagnostic
image build/layout checks also passed. The libraries are not linked into that
image yet, so this establishes compilation, not guest compiler execution.
Raw headers/symbols and the machine-readable receipt remain under the runner's
`target/mesa/`; target C libraries remain in `target/mesa/target-build/`.

The native cross-build now generates NIR Rust bindings from the actual AluminOS
SDK headers and NIR compile definitions, including bindgen's layout assertions.
It compiles the full no_std Rust compiler wrapper with the kernel's native
x86_64 JSON target (SysV floating-point ABI), and builds a C helper archive
containing generated inline wrappers, stream helpers and the errno adapter.
Bindgen excludes the ELF visibility flag during parsing, as upstream does,
so external function declarations are retained; ABI flags remain unchanged.

`spark-2/run.mLkrzT0Q` passed target compilation and five preparation/validation
regressions. All three C helper objects were independently checked as x86_64.
Artifacts and the binding receipt live in `target/mesa/target-compiler-rust/`;
Cargo output lives in `target/mesa/target-rust/`. These replace the host C ABI
for the compiler wrapper, but are not yet linked/executed in a guest. Target
NAK dependencies, C lowering passes, Vulkan backend and GPU execution remain.

The native build also compiles all 14 upstream NAK C lowering sources and the
algebraic generator output into `target/mesa/target-nak-c/libnak_c.a`. Sources
come from upstream's explicit Meson list; Ninja dependency files retain
incremental rebuilds. Its 15 x86_64 objects and preprocessing/postprocessing
entry points are checked by the same archive validator.

NIL's generated C declaration header omits the unnecessary drm_fourcc include:
its modifier declarations already use fixed-width integers and emitted numeric
constants. No ioctl compatibility header is introduced. Native NAK Rust bindings
are generated directly from nak_private.h with the AluminOS C flags, sharing
NIR types with the target compiler crate; Linux hardware-test/winsys declarations
are excluded. The bindings crate builds with the native JSON target.
`spark-2/run.lRN7Nv27` verified this combined target build; eight preparation
regressions passed. The subsequent incremental-build-log isolation check is
recorded in `target/nvk-port/mesa-target-nak-final.log`. Rust NAK's remaining
target dependencies and runtime hooks still need integration before guest use.

The full SM75+ Rust NAK compiler now cross-compiles with the native AluminOS
JSON target and native NIR/NAK bindings. Class/QMD/SPH descriptions and latency
tables come from the pinned upstream generators. Proc macros build for the ARM
build host; production hash collections and compiler modules use core/alloc.
The shared source adaptation still passes all 13 host NAK/runtime tests in
`mind/run.Wbn8AVbR`.

`spark-2/run.8n9KTUDW` passed the target build and verified exported
`nak_compiler_create`, `nak_compile_shader` and `nak_fill_qmd` definitions.
Cargo's machine-readable artifact messages determine the actual rlib path;
no assumption is made about Cargo's artifact directory layout. The artifact
receipt, symbol list and raw build events remain in `target/mesa/target-nak-rust/`.
The library still requires native allocator/log/unwind integration and linking
with the remaining C utility closure before guest shader compilation or GPU
execution can be claimed.

NIL now builds as a native no_std Cargo dependency alongside NAK. Its upstream
MIT image-layout, descriptor and tiled-copy code uses core, native libm and the
same guarded unwind boundary. Bindings and format-table objects use the target
SDK; NVIDIA PTE-kind constants come from Mesa's public hardware-header generator.
No DRM ioctl or Nouveau winsys dependency is introduced.

`spark-2/run.6QqxXqcR` passed the guest and final host validators for linear
1919x1079 RGBA layout, tiled mip/array bounds, an odd-sized 67x19 tiled-copy
round trip with guards, and rejection/recovery of an unsupported linear mipmap
request without modifying the output. NAK compilation checks also passed.
Reproduce with `ALUMINOS_MESA_BUILD=1 scripts/remote.sh run --runner spark-2
--target x86_64 --case cxx --timeout 120` (one shell command). Raw reports are in
`target/remote-evidence/spark-2/run.6QqxXqcR/`; preparation/build diagnostics,
including failed attempts, remain in `target/nvk-port/nil-*`.
This qualifies native CPU image-layout code; Vulkan rendering and GPU image
presentation through NVK remain unimplemented.

The native SDK build now also produces NVK's Vulkan frontend, MME helpers,
embedded query/indirect shaders and Mesa Vulkan runtime libraries. Upstream
entrypoint, class and shader generators are reused; host SPIR-V is validated
before its generated NIR bindings are compiled for AluminOS. The frontend
accepts an already-owned native `nvkmd_pdev`; instance enumeration and build
identity are explicit native hooks, not DRM discovery or ELF-loader lookup.
CUDA module import, external-fd sharing and surface extensions without a native
implementation are not advertised. DRM syncobj payload copying is not installed.
Image-format metadata uses fixed-width C types without importing ioctl headers.

`spark-2/run.xU6mu1gd` verified 115 x86_64 NVK objects and required instance,
device, draw, dispatch and native physical-device entry points. The undefined
symbol gate rejects DRM/Nouveau winsys dependencies. The same run passed the
existing guest NAK/NIL regressions and all final host validators. NVK itself
is not linked into that guest yet: native memory/queue operations, Vulkan GPU
render/readback and GPU-image presentation remain outstanding.
Reproduce with the `ALUMINOS_MESA_BUILD=1` CXX run command above. Archive receipts
and unresolved-symbol evidence are in `target/nvk-port/nvk-frontend-archives.json`
and `target/nvk-port/nvk-frontend-undefined-symbols.txt`; complete runs, including
failed attempts, remain under `target/remote-evidence/spark-2/` and
`target/nvk-port/nvk-*`. Spark host-generator dependencies include LLVM/Clang 18,
SPIRV-Tools development files, LLVM-SPIRV 18, libclc 18 and Ninja; Python tools
are pinned by `toolchains/mesa/host-requirements.txt`.

The native GR queue now submits resident command ranges through GPFIFO lists,
without copying their command payload into the completion page. Descriptor
scratch is allocated once per channel. Validation precedes publication; the
owner retains backing through shader completion and FIFO drain. A split method
must remain in the same publication, and one ring slot remains empty.
`mind/run.hB1tzR0L` passed both hardware cycles with immutable NAK dispatch
packets, a 511-entry publication crossing ring wrap, split-method continuation,
no-prefetch encoding and guarded shader-result checks. Reproduce with
`ALUMINOS_NAK_PROBE=1 scripts/remote.sh run --target x86_64 --case nvidia --timeout 120`.
Raw evidence is under `target/remote-evidence/mind/run.hB1tzR0L/`.
This verifies resident compute submission, not Vulkan rendering or a complete
NVK resource backend; the current probe still owns fixed mappings until reset.

The compute owner now also replaces an existing result-page mapping after its
queue drains, retaining both allocations through reset. It verifies the old
PTE, publishes the replacement and targets the external physical PDB through
the PF MMU invalidation port with system membar/global acknowledgement and a
bounded wait. Failure poisons the queue. The firmware VASpace invalidate call
was insufficient for this externally owned root: failed runs
`mind/run.zVRA9Fu1` and `mind/run.mUUMwQIf` retained stale result translations.
`mind/run.X7EkwGow` passed both complete hardware cycles after physical-PDB
invalidation, reusing the NAK QMDs and checking the new page plus unchanged old
page and guards. Resident diagnostic dispatches invalidate the scheduler cache
as NVK does at command-buffer begin. Use the same NAK probe command above;
raw evidence remains under the corresponding `target/remote-evidence/mind/`
directories. This establishes idle page replacement, not a dynamic allocator,
live directory growth, concurrent rebind, or early reclamation of old backing.

`mind/run.nAGvT3XS` extends that qualification to allocation after queue execution,
explicit unmap/invalidate, then map/invalidate at the same VA. Both final hardware
cycles passed, including untouched old backing and guarded new results. Leaf
transitions reject an unexpected old mapping and duplicate map/unmap operations.
The diagnostic no longer preallocates its replacement page. It still uses existing
leaf directories and retains both allocations until reset; directory growth and
early reclamation remain outstanding. Reproduction uses the same NAK command.

`mind/run.VmBMkY5h` additionally passed both hardware cycles fetching resident
commands through a newly mapped VA in a previously absent directory branch.
The VM owner now grows zeroed, independently allocated table pages while idle,
retains them through reset and checks every walked physical address against its
owned table storage. Context/shared/local reservations remain excluded.
Host tests cover discontiguous pages, path reuse, allocation failure with retained
partial growth, cycles and foreign tables. This removes the prebuilt-directory
restriction; concurrent updates, directory reclamation and the NVK API bridge
remain outstanding. The same NAK probe command reproduces this qualification.

`mind/run.NxqglI9Q` qualifies a retained C797 queue beside the existing retained
display/CE owner. It allocates a separate VASpace, external root, instance VRAM
and GR context, preserving CE's address space. Both cycles interleave 1026 GR
semaphore completions with 1026 CE uploads/readbacks and scanout presentations,
then free GR objects and reclaim its DMA backing only after the common FLR.
Reproduce with `scripts/remote.sh run --target x86_64 --case nvidia-retained --timeout 180`.
The GPU service can now retain both queue types after initialization; transferring
it into the libc/TLS task and connecting NVK remain outstanding. GR semaphore
completion is not shader execution or Vulkan rendering.

The `mesa-nvidia` image now moves that retained owner into the single native
libc/TLS task. `mind/run.XxnL3YCZ` passed two complete cycles: GR creation inside
the task, native NAK/NIL qualification, 514 GR completions, consuming GPU shutdown
and successful CXX entry/return. It shares the pinned VFIO/network machine
contract with `browser-nvidia`, without the browser archive or browser runtime.
Its 8 GiB bootstrap table capacity and separate emulated/VFIO DMA admission are
explicitly configured; earlier failures remain in `mind/run.tj3VD21d` and
`mind/run.nIq5Swlr`. The final image was built in `spark-2/run.sffJ0kN4`.
Build with `ALUMINOS_MESA_BUILD=1 scripts/remote.sh build --target x86_64 --case mesa-nvidia`,
transfer the reported immutable FAT directory to Mind, then run
`ALUMINOS_VFIO_ESP=<Mind FAT path> scripts/remote.sh run --target x86_64 --case mesa-nvidia --timeout 240`.
This connects live GPU ownership with the native Mesa runtime; NVK memory/queue/
sync operations and Vulkan rendering are still pending, with no software fallback.


### Native Vulkan browser compositor (current qualification)

With `ALUMINOS_MESA_BUILD=1`, `browser-nvidia` now uses the retained NVK
compositor on its dedicated native task. Scene packets leave the browser State
lock before Vulkan calls; GPU fences and display retirement gate reuse and
publication acknowledgements. The shared startup path initializes GR before
accepting NVK commands. Native Host callbacks use short local masks, not an IRQ
mask spanning Mesa execution. Ordinary frames do not read back scanout.

Build with the normal browser shell compile-command/assets inputs plus
`ALUMINOS_MESA_BUILD=1 scripts/remote.sh build --target x86_64 --case browser-nvidia`.
Transfer the reported FAT directory to Mind and run
`ALUMINOS_VFIO_ESP=<Mind FAT path> scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout 90`.
Without `ALUMINOS_MESA_BUILD`, the existing CPU profile is preserved.

`mind/run.rpM7MzuB` passed both complete browser cycles: startup, network, input,
GPU scanout pixel comparison and repeated window movement with return to origin.
The trace has separate capture, encode/upload and observed-retirement phases.
The immutable `gpu-startup-scanout.bin` is a diagnostic BGRA readback, checked by
hash after QMP capture; it is neither the latest frame nor a monitor photograph.
All raw data, including earlier failures, remains under `target/remote-evidence/`
and `target/nvk-port/`. `mind/run.mGAIOEPd` separately passed both native Mesa
regression cycles, including resource restoration and device shutdown.

This is an intermediate browser integration, not goal completion: 30-second
window movement averaged approximately 53 and 44 observed presentations/s in
the two runs. Controlled compositor-only pacing, long-run memory behavior,
and browser GPU teardown still need work. Browser-content rasterization remains CPU;
GPU Skia, WebGL/WebGPU and video are outside this compositor milestone.

The GPU browser profile no longer allocates the legacy full-screen CPU output;
its initial window and browser viewport follow the selected display extent.
Preedit is a retained, clipped Desktop image shared by CPU and Vulkan rendering,
including occlusion, publication reuse and removal. Host regression tests cover
the actual browser publication method and the full Desktop suite
(`mind/run.3kwmdMlN`). Both browser cycles passed in `mind/run.u4o1ejKB`.
Both native Mesa cycles passed in `mind/run.R8eler3j`: the translucent transient
layer matched scanout pixels, moving it uploaded zero bytes, and clearing it
released its texture. Full session teardown restored VRAM. These tests do not
establish physical IME interaction or sustained 60 fps.

Controlled immutable-window qualification now recreates four Vulkan compositor
sessions and measures 300 frames per session, with serial output and readback
outside each measured series. `mind/run.EwzOQUF5` passed both complete hardware
cycles: 2400 frames at the selected 1920×1280 mode, approximately 60.002 observed
presentations/s, maximum interval 16.682 ms, and no intervals over 16.9 ms.
Moving windows uploaded zero bytes; final scanout pixels matched the CPU oracle.
Closing windows reclaimed textures, and every session restored VRAM, live GPU
allocations and the entire process physical-memory pool to their baselines.
These are busy-polling capacity measurements, not production CPU-efficiency or
Ladybird frame-rate claims. Per-cycle `compositor-motion.json` retains phase
statistics; serial logs retain all samples.

This test exposed the x86 libc frg reactivation defect fixed by the normal input
derivative described in `toolchains/cxx/README.md`. Earlier failures, including
`mind/run.dfzuYRmc` and `mind/run.Jm5yLg7B`, remain archived: repeated sessions
grew the process pool despite releasing all GPU payload allocations. With the
fix, both real browser GPU cycles also passed in `mind/run.H03MjjG5`, including
startup scanout verification, input and repeated window movement. Reproduce
with the normal Mesa-enabled build and matching FAT image using the commands
above; raw artifacts remain under ignored `target/remote-evidence/` and
`target/nvk-port/`. Long-run browser lifetime, graceful browser GPU shutdown and
human confirmation of the GPU interface remain outstanding.

The longer real-browser run `mind/run.EttkaLAU` passed both remote host-validated
300-second cycles, each with 240 seconds of window movement and return to origin.
The complete traces contain 11346 and 10866 active presentations (approximately
47.3 and 45.3/s); these are not sustained 60-fps browser results. GPU composition
and scanout verification passed in both cycles. The local wrapper exited with a
shell parse error after downloading the successful remote reports: its source
was edited while it was running. The original log and explanation are preserved
in `target/nvk-port/browser-frg-long-300-run.log` and
`target/nvk-port/browser-frg-long-wrapper-note.txt`; do not treat that wrapper
exit as success. This run establishes longer browser operation, not continuous
browser memory accounting or orderly firmware shutdown.

Browser compositor shutdown is now an explicit request/acknowledgement path.
The compositor stops admitting frames, retires and acknowledges its submitted
frame, destroys the Vulkan session, performs native firmware shutdown and clears
the compiler stack scope before its pthread returns. Failures retain the existing
quarantine behavior; an acknowledgement cannot precede reclamation. Host tests
execute the production stop methods and ownership transfer, including pending
frames, repeated requests, device failure and exactly-once release.

Build with `ALUMINOS_MESA_BUILD=1 ALUMINOS_MESA_STOP=1` and the browser build
inputs above to enable the separate lifecycle qualification. It requests stop
60 seconds after entering the browser pump, requires acknowledgement within ten
seconds, and leaves the engine alive. Use the matching FAT with
`scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout 120`.
Both full cycles passed in `mind/run.YWOoPLA8`; each reported 77 reclaimed DMA
buffers / 112316416 bytes, no pending frame, and a live engine acknowledgement.
Both outcomes explicitly set `gpu_browser_shutdown_verified=true`; the report's
older generic acceptance text does not describe this newly qualified path.
The immutable CPU diagnostic snapshot remains readable for the host's final
capture and owns no GPU resources. This does not claim whole-browser teardown.

The normal build omits `ALUMINOS_MESA_STOP` (or sets it to `0`) and never stops
itself. Its prepared image is `spark-2/run.Evh9dSij`, copied to
`mind:/home/crab/Projects/AluminOS-build/target/nvidia/browser-ready-Evh9dSij-fat/`
for the next physical UI check. No human observation of this GPU build has yet
been recorded.


### Browser window lifecycle qualification

The shell refresh now runs from the existing owner render pulse as well as the
outer native pump. A nested Ladybird event loop can otherwise keep processing
input while the shell snapshot remains stale; reentrant refresh is suppressed,
and garbage collection remains at the outer safe boundary. Closing a page
invalidates its navigation identities before completing cancelled native
requests, so their continuations cannot replace a document during retirement.
Executable regressions cover refresh retry/reentry/revision deduplication and
the navigation race, including a variant without the cancellation fix.

`ALUMINOS_VFIO_BROWSER_WINDOWS=1` with the normal browser run exercises primary
resize/restore, an overlapping secondary browser, its resize, and acknowledged
close while an owned TLS response remains incomplete. Layout evidence comes
from completed presentations; a missing retirement acknowledgement fails the
run. The controlled pending-response fixture and input workflow have regression
tests. The URL keyboard mapping includes the QMP `minus` keycode.

Both 180-second cycles passed all host validators in `mind/run.sHgWsXja`, using
`spark-2/run.jt9fqRgt` and
`mind:/home/crab/Projects/AluminOS-build/target/nvidia/browser-live-jt9fqRgt-fat/`.
Reproduce with that FAT in `ALUMINOS_VFIO_ESP`,
`ALUMINOS_VFIO_BROWSER_WINDOWS=1 scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout 180`.
Reports, serial traces, lifecycle receipts and outcomes are retained under
`target/remote-evidence/mind/run.sHgWsXja/`; failed diagnostic runs remain under
`target/nvk-port/recovered-layout-run/` and `target/nvk-port/recovered-live-shell-run/`.
During the 30-second input-driven movement phases, cycles presented 1303 and
1135 frames (about 43.5 and 37.9 frames/s); this is not a 60 fps browser claim.
The separate controlled compositor throughput result above does not establish
physical visual correctness. Human observation of this GPU build remains
outstanding; the automated run ended before observation was requested.


For an attended physical check, add `ALUMINOS_VFIO_BROWSER_OBSERVE=1` to the
command above. After the first cycle's automated checks, the harness writes
`cycle-1/observation-ready.json` and keeps QEMU and the network fixture running.
It resumes the VM after diagnostic capture and repeats an eight-second window
drag until released, returning to the initial geometry each cycle. It checks
process liveness and QMP running state (the latter once per second). The operator
ends observation by creating the exact `observation-release` path printed in
that readiness record, only after receiving the observer's response. The
second cycle then runs normally. Observation has no automatic time limit;
SIGINT/SIGTERM still enters the normal cleanup path. Releasing it does not
assert physical visual acceptance: record the actual human report separately.


Final attended run `mind/run.NX6Aacwh` passed both complete host-validated
cycles. The observer confirmed an image on the 1920×1080 monitor and, during
the held repeating-motion phase, confirmed that the window moves. The report
retains that scoped human statement in `cycle-1/physical-observation.json`.
This establishes physical output and movement for the GPU build; it does not
establish a second GPU output. The current native render lease selects the
primary output only. The failed first observation attempt `mind/run.X7mOWQz0`
remains archived; the observation path now resumes QEMU after its diagnostic
capture before announcing readiness.

The rendering path retains native Vulkan images, views and descriptors separately
from CPU uploads, with command references and producer completion governing
reuse. These ownership boundaries are the basis for subsequent Skia image
sharing; an external Skia image-import API is not implemented here. CPU-painted
publications still require changed-row copies into reusable coherent staging.
The composed tiled image is copied on GPU into the display-owned linear scanout
allocation, matching the current display interface; there is no final CPU copy.
One outstanding frame serializes reuse of staging, commands and scanout leases.
The controlled 60 fps result includes this GPU copy, but its busy polling does
not establish the CPU efficiency or cadence of the ordinary browser executor.


### Skia Vulkan build prerequisite

`ALUMINOS_SKIA_BUILD=1 ALUMINOS_MESA_BUILD=1 scripts/remote.sh build --target x86_64 --case mesa-nvidia`
builds a separate Ganesh/Vulkan archive under the runner's ignored
`target/mesa/skia-vulkan/`. It derives compiler/ABI/font settings from the working
x86 CPU SDK without installing over that SDK. Profile tests reject another OS,
architecture, shared builds and implicit tool paths. The builder verifies every
archive member's x86_64 machine and the defined `GrDirectContexts::MakeVulkan`
implementation. The manifest records the archive, profile and license hashes.
Skia's optional bundled VMA is disabled; integration must supply the explicit
`VulkanMemoryAllocator` interface. The archive manifest records build verification only; hardware acceptance is
recorded separately by the opt-in native Skia probe below.


With the same selector, the `mesa-nvidia` image now links a Skia qualification
probe and wraps the existing native Vulkan device/queue. Its explicit memory
adapter uses dedicated allocations with accounting, coherent host mappings and
no hidden submit/wait operations. This is the measured baseline for integration,
not yet a pooled production allocator. Executable host tests cover memory-type
selection, map reference counts, persistent mappings, OOM/map-failure cleanup,
protected/noncoherent rejection and empty memory-type sets.

The native instance-proc adapter implements enumeration of an empty layer registry;
there is no Linux Vulkan loader/layer installation. All driver entrypoints still
come from NVK. A regression executes the actual enumeration and dispatch code.
This resolved the context-creation failure retained in `mind/run.vh13f7Ib`.

`spark-2/run.X5kqQkd3` produced the qualified image, copied to
`mind:/home/crab/Projects/AluminOS-build/target/nvidia/skia-X5kqQkd3-fat/`.
This is historical probe evidence; the current validator requires the image-sharing
qualification below, so rebuild rather than running that older image.
Both cycles in `mind/run.NJpaoC9Y` set `skia_vulkan_verified=true`: Ganesh/Vulkan
rendered an 80×64 background and rectangle, all 5120 pixels matched, and the
adapter's live allocated bytes returned to zero after context teardown.
The subsequent Mesa rendering, controlled-motion and shutdown validators also
passed. Readback is an explicit test oracle here; this does not yet qualify
GPU window sharing, Ladybird page rendering, fonts or browser performance.


The native compositor now imports a same-device, top-left, single-sample GPU
image without allocating texture upload storage. A bounded readiness callback
admits only completed producer work; success alone transfers the owner reference.
The compositor owns its view/descriptor and releases the producer exactly once
when the surface retires. Import errors retain caller ownership. Host regressions
execute production import, release and upload code with Vulkan dispatch mocks,
covering pending/error readiness, view/descriptor failures, in-flight release
rejection, forbidden CPU upload and teardown after an unbind failure.

The Skia qualification transitions its surface to shader-read layout and submits
without `GrSyncCpu::kYes`. One imported image is reused at two positions, with no
Skia readPixels or intermediate CPU upload. Only final scanout readback is used
as a diagnostic oracle: 24576 pixel comparisons include the vacated region.
Skia's default bottom-left origin caused the preserved failure
`mind/run.Ttx9WMb4`; explicitly creating top-left surfaces fixes it without a copy.

Build `spark-2/run.Ao6qvlH9` and both host-validated cycles of
`mind/run.TcLykxZF` passed the initial import/pixel/owner-reclamation checks, followed by
the existing native compositor and shutdown checks. Raw evidence is under
`target/remote-evidence/{spark-2,mind}/` and build transcripts under
`target/skia-vulkan-research/`. Reproduce using the current build:

```sh
ALUMINOS_SKIA_BUILD=1 ALUMINOS_MESA_BUILD=1 scripts/remote.sh build --target x86_64 --case mesa-nvidia
# Transfer the reported FAT directory to Mind, then:
ALUMINOS_SKIA_BUILD=1 ALUMINOS_VFIO_ESP=/home/crab/Projects/AluminOS-build/target/nvidia/skia-pool-4A3AYxMJ-fat scripts/remote.sh run --target x86_64 --case mesa-nvidia --timeout 180
```

This qualifies GPU image sharing, not Ladybird page integration or frame rate.
The probe polls readiness with a deadline; production import itself performs
only one observation. The native queue's existing serialization and the dedicated
Skia allocator remain work for the browser integration and performance stages.


GPU publications now pass through `aluminos-scene::Content::GpuImage` and the
production Rust scene renderer. The scene holds only extent, format and a lease;
it contains neither CPU pixels nor Vulkan handles/callbacks. Renderer namespaces
prevent cross-device/stale identity aliasing. Weak retirement probes let the GPU
task release imported resources only after scene readers and submitted work end.
Desktop GPU content accepts producer damage, invalidates changed extents and
keeps CPU snapshots explicit errors. CPU chrome outside GPU damage remains usable.

Host report `mind/run.Kl3zRNTg` covers namespace/republication identity, clipping,
resize/replacement, close with an outstanding composition, damage and CPU-path
rejection before mutation. Build `spark-2/run.7AztsLy7`, hardware report
`mind/run.cZsRFH1M`: both complete host-validated cycles passed. The current Skia
probe uses the real Rust retained scene for two positions and closure, checks
36864 final-scanout pixels, zero CPU uploads and final allocator reclamation.
It also rejects a foreign renderer publication without poisoning the live session.
The current receipt requires `scene=retained`; earlier probe images no longer
satisfy it. Ladybird render-thread integration remains pending.


The opt-in build now compiles an isolated `PaintingSurface` with Ganesh and
explicit top-left origin, plus `NativeSkiaBackend` using the borrowed native
device and allocator. It does not enable Ladybird's Linux `USE_VULKAN` path or
replace the CPU SDK. The adapter publishes a retained Gfx surface with asynchronous
completion and rejects CPU/foreign-context surfaces. Its recording flush leaves
submission to the publication boundary. Queue access is confined to the GPU task;
render-thread dispatch is not connected yet.

Build `spark-2/run.gCur3ciq`, hardware report `mind/run.AD30pXtT`: both complete
cycles passed the existing scene/pixel/reclamation test using actual
`Gfx::PaintingSurface` construction. The same executable verifies CPU raster
surface access and GPU-publication rejection. The receipt now additionally
requires `producer=painting-surface`. These are surface-level checks, not yet
Ladybird display-list/page rendering, fonts, scrolling or browser performance.


`NativeGpuSurfacePool` bounds current-size storage to two lazily allocated
surfaces per window. A surface is writable again only when the pool is its sole
Gfx owner; imported publications retain it through GPU retirement. Resize drops
pool references without revoking old publications. Build `spark-2/run.4A3AYxMJ`
and both complete cycles of `mind/run.V2e7kmaB` verify full-slot backpressure,
same-size reuse, resize with two retained old surfaces, unchanged old-image
pixels and final reclamation. The probe also exercises the deferred recording
flush before publication. This does not yet connect rendering-thread dispatch.
