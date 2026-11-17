# USB subsystem: scope and qualification

The implementation targets the installed QEMU device models through xHCI in one
ordinary AluminOS image. Both pinned execution binaries report QEMU 8.2.2.
The inventory and version output are retained in
`target/usb-expansion/qemu-{mind,spark}-devices.txt` and adjacent files.
CD-ROM, FTDI serial, MTP, smartcards, U2F/CanoKey and Braille are excluded.
EHCI/OHCI/UHCI remain optional separate work.

## Implemented behavior

| Area | Implemented and exercised behavior |
| --- | --- |
| xHCI/core | Control, bulk, interrupt and isochronous OUT; supported endpoint speeds and SuperSpeed companions; bounded rings, interrupts, cancellation, timeout, endpoint reset and recovery |
| Ownership | Up to 32 hardware-bounded slots; independent function IDs, rings and DMA regions; multiple xHCI owners; reuse only after successful device/slot/controller fences |
| Composite devices | Multiple HID interfaces and bulk functions; native audio + two independent BOT functions + HID; model coverage for CDC/RNDIS + disk + audio + HID |
| Hubs | Nested QEMU full-speed hubs through five levels; repeated leaf and whole-branch hotplug; descendants retired before parents |
| HID | `usb-kbd`, `usb-mouse`, `usb-tablet`, `usb-wacom-tablet`; keyboard text/LEDs, relative/absolute input, wheel where supported, pen contact/eraser, release of held inputs on removal |
| Storage | `usb-storage`, `usb-bot`, `usb-uas`; multiple LUNs, read/write/flush, full-image checks, cancellation and recovery, removal during read/write and persisted-data reconnect |
| Ethernet | `usb-net` CDC and explicit RNDIS selection; real HTTPS traffic and recovery of an unfinished response across three NIC replacements |
| Audio | UAC1 stereo 48 kHz S16 playback, control negotiation, three queued periods, repeated leases, exact source validation and live PipeWire graph consumption |

The configuration parser preserves class-specific descriptors and alternates,
checks endpoint ownership/counts and rejects malformed descriptors before class
selection. Enumeration alone is never the acceptance criterion.

## Requirement audit and executable coverage

| Requirement | Relevant executable evidence |
| --- | --- |
| Malformed descriptors/reports, lengths and companions | `drivers/usb/tests/configuration.rs`, `protocol.rs`, `composite_hid.rs`, `wacom.rs`; deterministic mutation sweeps and bounds checks |
| Ring wrap, overflow, stale events, IRQ arm/recheck | `protocol.rs`, `controller.rs`, `control.rs`, `controller_io.rs`; published TRBs consumed by the model, not just descriptor assertions |
| DMA lifetime and failed fences | `controller_io.rs`, `controller/bulk_regions.rs`; exhaustion of all 32 regions, failed retirement preservation, 1000 pool reuse cycles, 300 concurrent function cycles |
| Cancel/timeout/reset/error recovery | `bot.rs`, `uas.rs`, `controller_io.rs`, Ethernet and audio session tests; no replay of interrupted writes and no premature success/reuse |
| Hotplug without stuck input or retained owners | `hub_controller.rs` exercises 32 branch lifetimes and child-first disable; native workflows exercise 24 leaf and three subtree replacement cycles, held-modifier release and owner joins |
| Disk integrity | Native two-LUN/eight-cycle diagnostics, full media digests, timeout recovery and read/write removal/reconnect validators |
| Real network | Nonce-bound HTTPS receipt after byte-for-byte verification of a 2621440-byte response across NIC replacements |
| Audio content and continuity | Every frame in three native clips checked against the WSOLA onset/gain reference; three live PipeWire leases require complete consumption/drain, monotonic graph clock, zero shortages and zero tick discontinuities |
| Negative audio control | `scripts/test-usb-audio-sink.py` deliberately starves the producer and requires detection; rejects missing drain, incomplete PCM, clock errors and transport overflow |
| Class concurrency | Native trace must bracket each disk's data IN/OUT and HID IN with nonzero audio within 100 ms; missing, silent, reordered or overflowed traces fail |
| Ordinary system lifecycle | All full-workflow reports below require host validation, persistent-root verification and normal shutdown; Mind additionally verifies NVIDIA/GPU shutdown |

Host regression suites passed on Spark `run.PcS891OW` and Mind `run.0Yi9Al7I`.
They include USB driver tests, host validators and the native audio/condition
protocol fixtures. The source audit
`target/usb-expansion/usb-final-source-audit.json` compares 5634 non-documentation
files with both runner checkouts and reports no differences. Later edits to
this document do not change the executed runtime.

## Current ordinary-system acceptance

Report IDs below resolve under `target/remote-evidence/<runner>/<report>/`.
Each directory retains its summary, invocation paths and raw evidence. Spark
uses aarch64 with virtio GPU; Mind uses x86_64 with the pinned NVIDIA passthrough
configuration. These are hardware configurations of the same system.

| Workload | Spark report | Mind report |
| --- | --- | --- |
| Two native BOT functions + HID + live audio; tablet, RNDIS, two controllers, five-level hubs | `run.ZoTe4UVF` | `run.4XqXIyWa` |
| Repeated combined workload and normal shutdown | `run.met8ZlQv` | `run.4VHTonHu` (both cycles) |
| SuperSpeed UAS, two LUNs, RNDIS, tablet, composite HID and standalone USB audio | `run.G8574lzm` | `run.mATDih43` |
| HighSpeed BOT, CDC, Wacom, composite HID and standalone USB audio | `run.5Xbld2Vj` | `run.p8xX3Au1` |
| Relative mouse, CDC, two native BOT functions + HID + live audio | `run.FauuemEu` | `run.sKcT85V4` |

The native composite audio workload uses three two-second clips: 288000 source
frames total. All three host leases on each machine reported zero shortages
and zero graph-clock discontinuities. The longer window allows the disk
workload's initial reads to finish during playback; the interleaving validator
is unchanged. Standalone QEMU WAV checks retain their half-second input and
separately validate exact samples, but do not independently prove presentation
timing.

The current UAS and BOT outcomes verify two LUNs, eight diagnostic cycles,
timeout recovery, removal during read and write, reconnect and full images.
Wacom outcomes verify contact/eraser at the shared input sink. Every report
above passed final host validation, root verification and ordinary shutdown.
Copied outcomes and traces remain under `target/usb-expansion/usb-long-audio-*`,
`usb-stability-*`, `usb-uas-current-*` and `usb-audit-*`.

## Reproduction

Use the normal runner; do not build or execute tests on the desktop:

```sh
scripts/remote.sh host-test --machine spark-3 --case input
scripts/remote.sh host-test --machine mind --case input
scripts/remote.sh usb-audio-sink-check --machine spark-3
scripts/remote.sh usb-audio-sink-check --machine mind
```

Combined live-audio workload:

```sh
ALUMINOS_USB_COMPOSITE=audio-storage-pair ALUMINOS_USB_INPUT=1 \
ALUMINOS_USB_CONTROLLERS=2 ALUMINOS_USB_NETWORK=1 \
ALUMINOS_USB_NETWORK_MODE=rndis ALUMINOS_USB_POINTER=tablet \
ALUMINOS_USB_HUBS=5 \
scripts/remote.sh run --machine spark-3 --case browser --timeout 60
```

For Mind use `--machine mind --timeout 90` and
`ALUMINOS_VFIO_CYCLES=1 ALUMINOS_VFIO_DRAG_SECONDS=2
ALUMINOS_VFIO_BROWSER_SCROLL=1`. Two cycles are supported for repeated shutdown
qualification. For relative mouse use `ALUMINOS_USB_POINTER=mouse`; the final
mouse qualification used CDC.

For the UAS combination use `ALUMINOS_USB_COMPOSITE=1`,
`ALUMINOS_USB_AUDIO=1 ALUMINOS_USB_STORAGE=1 ALUMINOS_USB_STORAGE_MODEL=uas`
with the same controller/network/hub options. For HighSpeed BOT/Wacom use
`ALUMINOS_USB_STORAGE_MODEL=bot ALUMINOS_USB_SPEED=high
ALUMINOS_USB_NETWORK_MODE=cdc ALUMINOS_USB_POINTER=wacom`; omit the Mind scroll
option because this Wacom model has no wheel. See [usb-input.md](usb-input.md)
for input routing and host setup.

The native USB/IP fixture uses an owned private VHCI transport and disposable
media. Its input is emitted only after every interface is claimed by usbfs.
The live audio probe runs in the invoking user's PipeWire session even when
VFIO orchestration requires root. It needs PipeWire development headers and
`pkg-config`; it creates a temporary private sink without changing defaults.

## Limits and retained failures

- PipeWire qualification measures live host graph consumption with a fixed
  200 ms admission buffer. It does not measure physical speakers or acoustic
  latency. The probe is bounded to 1 MiB per lease; overflow fails the test.
- QEMU full-speed hubs are covered, not physical high-speed hub transaction
  translators. This is emulator support, not general physical USB passthrough.
- QEMU PenPartner exposes two pressure levels and no wheel. DOM stylus events
  and physical Wacom hardware are not qualified.
- An interrupted write may leave old or new bytes in its submitted range.
  Reconnect validates the permitted result; it does not promise atomic writes.
- Coverage is representative class concurrency plus targeted local ownership
  invariants, not every Cartesian combination of devices and configurations.
- Older Mind `run.5q3fxREQ` stopped at audio worker join; Spark `run.cvT4qyQ2`
  failed normal browser shutdown. Their causes remain unexplained. Current
  repeated workflows pass and improved phase/call-site diagnostics are retained;
  no specific shutdown-race fix is claimed.

Failed attempts remain evidence. In particular, delayed-write audio barriers
exceeded ordinary transfer deadlines and were removed, and the initial live
Mind audio attempt selected root's nonexistent PipeWire session before the
invoking-user fix. No timeout was relaxed or failed run discarded for acceptance.

The detailed development chronology is archived at
`target/usb-expansion/usb-development-history.md`; original run reports and raw
artifacts remain in their invocation directories. Generated evidence is ignored
and is not part of the reviewable source diff.
