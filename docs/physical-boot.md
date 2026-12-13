# Physical boot on Khadas Mind

Mind boots AluminOS on the Intel Core Ultra 7 255H with Wi-Fi as its management link. Linux stays first in UEFI `BootOrder`. Use the AluminOS firmware entry for a single trial.

## Build and stage

The ESP directory `/boot/EFI/AluminOS` holds Limine, `kernel.gz`, `browser-resources.tar` and the shared boot modules `root-volume`, `journal-key`, `trial-watchdog` and `wifi.conf`. The persistent ext4 partition `/dev/nvme0n1p4` contains `/res/`, `/licenses/`, `/etc/aluminos`, `/home/browser/profiles` and `/native/quake`.

**Always deploy the ESP resource archive and ext4 `/res/` and `/licenses/` together from the same build.** Hand-copying EFI files alone can leave DerpBird unable to load `resource://ladybird/desktop/group.html`.

From the project checkout, build on Mind and invoke the physical installer through the runner. Confirm with `efibootmgr -v` on Mind that Linux is first in `BootOrder` and entry `0006` points to AluminOS.

```sh
./scripts/remote.sh build --machine mind
./scripts/remote.sh deploy-physical --machine mind --ext4 /dev/nvme0n1p4 --bootnext 0006
```

The deploy command stages the ESP and synchronizes ext4 as one deployment, verifies the result and sets one-shot `BootNext`. Mind remains in Linux until reboot. Start supervision before rebooting. With supervision already running, append `--reboot` to the deploy command to boot immediately.

To check an existing deployment without writes, run

```sh
./scripts/remote.sh deploy-physical --machine mind --ext4 /dev/nvme0n1p4 --verify-only
```

## Supervise over Wi-Fi

On spark-3, run three independent systemd user services. These examples assume a checkout at `~/Projects/AluminOS`, a receiver at `192.168.8.166:48162` and a guest at `192.168.8.130:48162`. Match the endpoints to the trial configuration. Store the same private 32-byte control key used by the guest at `~/.config/aluminos/journal-key`.

```sh
cd ~/Projects/AluminOS
state="$HOME/.local/state/aluminos"
peer=192.168.8.130:48162
key="$HOME/.config/aluminos/journal-key"
mkdir -p "$state/early" "$state/journal"
systemd-run --user --unit=aluminos-mind-early -p Restart=always \
  /usr/bin/python3 "$PWD/scripts/boot_journal_receiver.py" 192.168.8.166 "$state/early" --port 48162 --serve --retain 3
systemd-run --user --unit=aluminos-mind-supervise -p Restart=always \
  /usr/bin/python3 "$PWD/scripts/remote_control.py" "$peer" supervise --key "$key"
systemd-run --user --unit=aluminos-mind-journal -p Restart=always \
  /usr/bin/python3 "$PWD/scripts/remote_control.py" "$peer" follow --key "$key" --archive "$state/journal"
```

Keep the spark-3 user manager running throughout the trial. The receiver stores early journals, the supervisor renews the watchdog lease and the follower archives the guest journal. Inspect service output with `journalctl --user -u aluminos-mind-supervise -u aluminos-mind-journal -u aluminos-mind-early`.

## Inspect and return to Linux

From the same spark-3 shell, inspect the guest and launch the vkQuake timedemo.

```sh
control() { python3 scripts/remote_control.py --key "$key" "$peer" "$@"; }
control status
control devices
control presents
control power
control sample-display
control launch vkquake -- -current -timedemo-quit -nosound -pinnedworkers 0,1,2,3 +vid_vsync 0 +host_maxfps 0 +r_rtshadows 0 +timedemo demo1
```

For interactive debugging, use `control trace-waits` and launch an installed
program with `control launch win64 -- /native/win64/gdi_input.exe`. Input
can be sent at any time after launch.

```sh
control screenshot --out target/desktop.png
control screenshot --region 100 100 360 240 --out target/window.png
control pointer --position 4800 7400 --button press
control pointer --position 4800 7400 --button release
control keypress --chord tab
control status
```

Pointer positions use 0..65535 on each axis. A screenshot region uses
physical pixels in X, Y, width, height order and preserves native resolution.
Adjust the click to the visible window. Use `control stop-win64` to stop the
application tree and wait for `running:false live_workers:0` before restarting.

For a short offline trial, run `control control-only` from the supervising
machine on the same subnet. Confirm `network-mode=control-only` with
`control status` before launch. The network owner then permits only ARP and
the control TCP port with this peer until reboot. Run supervision and journal
collection on that same peer. Complete the trial before the DHCP lease expires.
This mode leaves local IPC and disk writes enabled. It provides no process
or memory isolation.

Use `control reboot` for clean shutdown and reboot. Firmware consumes `BootNext` once, so the next boot follows the Linux-first order. If supervision drops after AluminOS arms the Intel TCO hardware watchdog, lease expiry resets Mind back to Linux. Earlier firmware and kernel startup are outside watchdog coverage. Reserve `control force-reset` for emergencies because it can lose unflushed writes.
