# QEMU USB input

The ordinary system image supports QEMU's PCI xHCI controller (`1b36:000d`),
`usb-kbd`, `usb-mouse`, `usb-tablet` and QEMU's `usb-wacom-tablet`. Select devices at launch; kernel composition and the
persistent system root do not change:

```sh
scripts/remote.sh build --machine spark-3
ALUMINOS_USB_INPUT=1 scripts/remote.sh run --machine spark-3 --case browser --timeout 90
scripts/remote.sh build --machine mind
ALUMINOS_USB_INPUT=1 ALUMINOS_VFIO_CYCLES=1 ALUMINOS_VFIO_DRAG_SECONDS=2 ALUMINOS_VFIO_BROWSER_SCROLL=1 scripts/remote.sh run --machine mind --case browser --timeout 90
scripts/remote.sh host-test --machine spark-3 --case input
scripts/remote.sh host-test --machine mind --case input
```

Set `ALUMINOS_USB_POINTER=tablet` alongside `ALUMINOS_USB_INPUT=1` for the
absolute tablet; the default is `mouse`. Both use the same image, hotplug checks,
document interaction and shutdown validation. Tablet coordinates are normalized
from its HID logical range; button edges follow motion in the same report.

Use `ALUMINOS_USB_POINTER=wacom` for QEMU PenPartner vendor mode. It supports
absolute coordinates, contact/barrel buttons and eraser/two-level pressure in
the shared input stream. Its vendor reports contain no wheel: use
`ALUMINOS_VFIO_BROWSER_SCROLL=0` for the Mind Wacom check. This does not qualify
physical Wacom hardware or DOM stylus events. The runner verifies pen contact
and eraser receipts in `usb-pen.json` before ordinary pointer interaction.

The HID driver delivers keyboard, relative motion, buttons and wheel events to
the shared input service. Lock keys send one-byte output reports for Num Lock,
Caps Lock and Scroll Lock, preserving the other LED bits; a reconnected keyboard
inherits the current state. Mouse disconnect releases held buttons; reconnect
enumerates and configures a fresh slot. DMA storage stays retained, and a slot
is reused only after Disable Slot completes. Normal system shutdown halts xHCI.

Set `ALUMINOS_USB_HUBS=1` through `5` to place the pointer behind nested QEMU
full-speed hubs. The keyboard stays on a root port. The runner verifies actual
routes and adds three whole-branch removal/recreation cycles after leaf hotplug.
Depth two with mouse and depth five with tablet are qualified on both machines.

The runner checks actual document typing through a nonce-bound HTTPS receipt,
24 mouse unplug/replug cycles, six lock-key output completions, rendered
interaction/scrolling and ordinary Ctrl+Alt+Delete
shutdown. Mind also checks completed NVIDIA presentation and window dragging.
Full results and retained remote artifact locations are in
`target/remote-evidence/<runner>/latest.json` and its linked report. A successful
guest message alone is not completion; inspect `outcome.json` on both machines.

The input coverage described here is limited to emulated HID devices and QEMU full-speed hubs,
boot-protocol keyboards and bounded mouse report descriptors. It does not yet
qualify physical USB passthrough, high-speed hub transaction translators, audio, webcams, gamepads,
or general hardware xHCI controllers. LED validation establishes successful
SET_REPORT status completion, not observation of a physical indicator.

USB storage and the shared owner service have separate qualification evidence in
[usb-development.md](usb-development.md).

`ALUMINOS_USB_NETWORK=1` alongside `ALUMINOS_USB_INPUT=1` adds QEMU `usb-net`
on root port 4. The driver selects CDC when the device offers both CDC and RNDIS;
RNDIS-only devices retain their RNDIS configuration. The ordinary HTTP worker
then claims the USB NIC; the validator requires its explicit transport marker.
HTTPS interaction, 24 HID hotplug cycles and normal shutdown passed on both
architectures in both QEMU modes (RNDIS before CDC preference was added).
The runner also removes/recreates the NIC three times while a 2.5 MiB HTTPS
response remains unfinished. The server releases the remaining body afterward;
the guest compares every byte and acknowledges with the invocation nonce.
The logical client reconnects to a fresh generation on the
same controller with the same MAC; it never replays old queued USB frames.
Continuous traffic during removal and throughput qualification remain pending.
The eight-slot controller limit also counts hubs:
do not combine five hubs, keyboard, pointer, disk and NIC in one launch.

Add `ALUMINOS_USB_STORAGE=1` to exercise disposable two-LUN disks through the
ordinary storage clients. `ALUMINOS_USB_STORAGE_MODEL=uas` selects UAS; the
default is `bot`. The same normal image runs both transports. The full check
includes read/write/flush, timeout recovery, cable removal during I/O and
persisted-data reconnect. `ALUMINOS_USB_STORAGE_CANCEL=1` instead exercises
cancellation of a pending independent reader during normal shutdown.

`ALUMINOS_USB_SPEED=high` disables the xHCI SuperSpeed ports and qualifies UAS
at 480 Mb/s using Ready IUs. The default `super` retains the SuperSpeed ports.
This is a controller launch setting, not a different kernel/image. The host
checks the disk's actual negotiated speed. HighSpeed cancellation observes a
read waiting for Ready; SuperSpeed cancellation observes its submitted data IN.

USB audio playback is available for qualification with `ALUMINOS_USB_AUDIO=1`
alongside `ALUMINOS_USB_INPUT=1`. The shared runner adds a full-speed QEMU USB
speaker on port 5 and captures `usb-audio.wav` in its invocation/cycle directory.
The ordinary browser fixture plays a half-second stereo tone through the native
USB PCM backend on click/key. Host validation checks the actual recorded signal.
This remains experimental: exact continuity/tail preservation and intermittent
media teardown failures are still under investigation. A successful tone check
alone is not full audio qualification; see `docs/usb-development.md` for run IDs
and retained failures.

USB audio qualification performs three host-admitted playback lifetimes per boot.
Each next cycle waits for a successful media receipt and native USB lease close;
the WAV validator checks each complete source separately. Intentional gaps between
cycles are not continuous-playback evidence. Per-cycle receipts and host admission
files are retained in the invocation's `https/` directory.

To select a particular Ethernet protocol, set
`ALUMINOS_USB_NETWORK_MODE=rndis` or `cdc` alongside `ALUMINOS_USB_NETWORK=1`.
The default `auto` prefers CDC when available. Explicit selection rejects a
missing protocol and remains effective after hotplug; it is a runtime boot
module on the same system image. The host checks the initial and all three
replacement NIC publications against the selected protocol. Full native RNDIS
qualification passes on Spark and Mind, including the three network replacements,
root validation and ordinary shutdown. See `usb-development.md` for retained
evidence and the GC mapping race corrected during qualification.

`ALUMINOS_USB_CONTROLLERS=2` runs two independent xHCI PCI functions. The keyboard
moves to `usbkeys.0`; the pointer, nested hubs and optional class devices remain
on `usb.0`. The default is one controller. Both owner services must start, shut
down their hardware and join. The split keyboard/pointer plus RNDIS/hotplug
workflow is qualified on Spark and Mind; cross-controller storage/audio layouts
and simultaneous topology changes on both controllers remain outside this run.

`ALUMINOS_USB_COMPOSITE=1` adds a native two-keyboard composite gadget on port 6
through usb-host. It requires installed libcomposite, usb_f_hid, usbip_vudc and
vhci_hcd host modules, an unused virtual UDC, and passwordless sudo for the fixture
worker. Run `scripts/remote.sh usb-fixture-check --machine <machine>` to verify the
host fixture. The ordinary VM workload checks each interface's input, LED fanout,
authenticated document text and held-key release on removal. It uses a local
socket pair, not a USB/IP network listener. This option requires USB input and
must use a QEMU binary built with libusb (the current ARM pin includes it).

`ALUMINOS_USB_COMPOSITE=hid-storage` extends that fixture with a writable BOT
interface. It creates a disposable 64 KiB image, exercises the ordinary guest
storage consumer and eight write/flush/read cycles alongside HID, compares the
whole image, and checks held-key release on removal. Do not combine this mode with
`ALUMINOS_USB_STORAGE=1`: it owns the storage workload. The separate UAS scenario
continues to cover multiple LUNs and fault/reconnect behavior.
