# Early Ethernet on Q35

For Wi-Fi-first bare-metal trials on Mind's internal disk, use the [physical boot runbook](physical-boot.md)
and `toolchains/boot/install_physical.py`. Use spark-3 as the supervising host.

Start the journal receiver on the debugging machine with an address reachable from the guest and an existing output directory.

```sh
python3 scripts/boot_journal_receiver.py "$listen_address" "$output_directory"
```

The receiver prints its IPv4 address and allocated TCP port. Pass that pair to the runner.

```sh
scripts/remote.sh run --machine mind --gpu virtio --case boot-network --journal-peer "$peer"
scripts/remote.sh run --machine mind --gpu virtio --case boot-network --usb-hub --journal-peer "$peer"
```

Start a fresh receiver for each run. The first command uses emulated USB Ethernet. The second assigns the physical PCI xHCI function that owns the external Ethernet hub and restores its host driver when QEMU exits. Both runs use the published system image and place the collector endpoint in the boot transaction. A normal boot has no journal destination.

The receiver saves a length-prefixed transfer as a raw journal file, then echoes the complete transfer. The guest checks the response against its snapshot before closing the USB network session. A guest receipt proves bidirectional delivery. The runner also records subsequent kernel failures separately in its report.

On Mind, the guest enumerated both external hubs and the RTL8153 and obtained a lease from Spark. Q35 provided the guest's ACPI namespace, DMAR table, PCI topology and Limine framebuffer. Physical assignment covered the controller, hub and Ethernet traffic. Direct boot still needs verification of Mind's UEFI memory map and graphics mode, firmware ownership and power state of the controller, native DMA and interrupt remapping, and native boot storage. The early DMA path reads the translation-enable status for each DMAR unit. With translation disabled, root-attached xHCI and virtio block devices use the physical addresses of retained DMA buffers. An active foreign translation root is rejected. Virtio block negotiates ACCESS_PLATFORM before bus mastering. Additional PCI requesters still need their own admitted mappings.

### Booting from a USB disk

On the x86 build runner, write the published deployment to an unmounted USB
stick using its whole-device ID. This replaces the partition table and data.

```sh
sudo python3 toolchains/boot/write_usb.py target/system/mind "$usb_by_id" --journal-peer "$peer"
```

For WPA2-Personal autoconnection, pass `--wifi-profile /path/to/wifi.conf` to
the USB writer. The profile is stored on the deployment ESP. Protect both the
source file and the boot medium because the derived key grants network access.

```ini
[Network]
SSID=your network name
[Security]
PreSharedKey=<64 hexadecimal digits of the WPA2 key>
[Settings]
AutoConnect=true
```

The station matches the configured SSID against the scan results on boot.
Set `AutoConnect=false` to leave network selection to the panel.

The journal endpoint is optional. The kernel reads the root partition GUID
from the EFI boot modules. During a USB-root mount the boot thread services
the xHCI storage queue. Once the USB service starts it owns the controller
and signals the filesystem owner on I/O completion.

Exercise the written stick in QEMU with temporary guest writes:

```sh
scripts/remote.sh run --machine mind --gpu virtio --case browser --boot-media "$usb_by_id" --timeout 120
```

For regression testing, `--boot-media image` presents the normal deployment
transaction as a USB disk, including on the aarch64 virtual runner.

## Supervised hardware trials

Keep the journal collector running with `--serve` across initial discovery, device failure and reboot. Use the same private 32-byte key on the supervising host and in the trial image. The management client connects to the guest's DHCP address and the configured journal port.

```sh
python3 scripts/remote_control.py "$guest:$port" follow --key "$key" --archive "$output_directory"
python3 scripts/remote_control.py "$guest:$port" status --key "$key"
python3 scripts/remote_control.py "$guest:$port" reboot --key "$key"
```

For a one-time USB boot on a supported Intel TCO v6 platform, the media writer accepts `--journal-peer`, `--control-key` and `--trial-timeout SECONDS`. Keep Linux first in the firmware boot order and select the USB entry with BootNext. After PCI discovery, AluminOS enables the hardware timer. Spark renews the lease in one authenticated request bound to the current boot ID. A stale supervisor cannot renew a replacement boot. The legacy manual `keepalive` command also renews an active trial. Reading logs leaves the countdown running. If the trial loses contact, timer expiry requests a hardware reset and the next boot follows the normal firmware order. Firmware execution and the kernel stages before the watchdog is armed are outside this coverage.

The archive keeps the three most recent boot identities. The collector reconnects at the saved byte offset and reports gaps if the guest ring wraps while disconnected. On Spark the user services were installed as `aluminos-mind-early` and `aluminos-mind-journal`. Use `journalctl --user -u aluminos-mind-journal` to inspect collector errors.
