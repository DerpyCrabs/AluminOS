# Isolated ARM Linux comparison VM

Running on Spark3 at `/home/crab/Projects/AluminOS-linux-comparison`.
This task sets up the Linux OS/SSH only; no Ladybird build, desktop installation,
benchmark or rendered-browser comparison is claimed.

Actual guest verification: Ubuntu24.04.5 LTS, Linux6.8.0-147-generic aarch64;
cloud-init `done`, errors[], DataSourceNoCloud from/dev/vdb. SSH and passwordless
sudo for the isolated guest user work. QMP confirms KVM enabled, one CPU and
2147483648bytes. Linux reports1999248kB MemTotal after reserved/kernel memory.
The64GiB sparse overlay grew its root filesystem to61GiB (60GiB free initially).

Access from the shared host (the key stays on Spark3):

```
ssh spark-3 /home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh uname -a
ssh spark-3 /home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh 'sudo -n id'
```

Guest user `aluminos` authenticates with a fresh private key stored only remotely
at `private/id_ed25519`, mode0600. Password SSH/root SSH are disabled in the seed.
No private key was printed, hashed into evidence or copied into the repository.
Host forward binds only127.0.0.1:2233; there is no public SSH/VNC/QMP listener.
QMP is `run/qmp.sock` mode0600 under the0700 workspace; serial is `run/serial.log`.
QEMU PID is retained in `run/qemu.pid` (initial1921058). VM remains running for
parent dependency/build work; no automatic teardown or restart is performed.

## Authenticated inputs

Official dated source: https://cloud-images.ubuntu.com/noble/20261017/ .
`gpgv` verifies SHA256SUMS.gpg with the existing host keyring
`/usr/share/keyrings/ubuntu-cloudimage-keyring.gpg`. Signing fingerprint:
`D2EB44626FDDC30B513D5BB71A5D6C4C7DB87C81`, UEC Image Automatic Signing Key;
signature dated2026-10-17. Both downloaded files match signed entries:

* noble-server-cloudimg-arm64.img:
  `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e`
* noble-server-cloudimg-arm64.manifest:
  `820cdc3ef86f90ed996308913718960b6dbd1bccf8cd7cfad4032d0344f60711`

Image is qcow2 and remains remote/read-only0444. Writable `run/root.qcow2` uses
that immutable backing; no base mutation, host package install or host sudo was
performed. Seed contains only the public SSH key/configuration. Guest packages
before additional dependency work are retained in `evidence/vm/guest-packages.log`.
Signed image package manifest, host package/tool hashes and keyring hash are also
retained. Slow initial download was interrupted to increase the bounded timeout
and resume the same partial image; original attempt log remains separate.

## Matched machine, explicit Linux disk differences

`launch.py` verifies and uses existing pinned
`/home/crab/qemu-arm-net/build/qemu-system-aarch64` and its pinned libslirp. It
copies the exact CODE, pristine VARS and ramfb ROM from completed AluminOS
run.vyFjD4ys (firmware copied into this workspace; writable VARS starts pristine):

| Artifact | SHA256 |
|---|---|
| QEMU |0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446|
| libslirp |8323b74b15d0636350d559cdbf38ad9b8460f20580c1a45e9cad02ffe1164e0e|
| CODE |edc5918cad7caa122afc3d35867a4ffd4b2dcd7f44a6122433315bfa17dbd943|
| pristine VARS |b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f|
| ramfb ROM |547afbe25102dd113e6c6c20a84d135e252ad2ba0d35521c097abbe16b85c29a|

Machine remains virt-8.2/gicv3/ACPI, host CPU/KVM,1vCPU/2048MiB, ramfb, modern
virtio keyboard/tablet/network and empty network romfile. No accelerated GPU or
3D device is present. Linux requires an additional writable modern virtio-blk
OS disk and a readonly modern virtio-blk NoCloud seed disk; those are explicit
comparison differences. No AluminOS boot FAT disk is attached. `-L` first-searches
the pinned ramfb directory; this does not claim QEMU default search dirs removed.
Display is headless with ramfb retained, not a host browser or GUI installation.

Exact argv/environment are retained in `evidence/vm/command.json`; QMP shows
actual CPU/memory/KVM/PCI topology, and ldd proves the selected libslirp path.
Linux/cloud-init/SSH verification logs and all signed metadata are in
`evidence/vm/`. First prepare and the explicit download-resume recipe are
retained. For a completely new VM, prepare.py requires an absent workspace;
`--resume-download` only permits an incomplete download with no overlay/key.
launch.py refuses an existing PID state rather than silently replacing a VM.

Parent integration: `launch.py --profile build` temporarily selects 8vCPU/32GiB
for compilation, after a clean guest shutdown. `--profile benchmark` (the
default) restores 1vCPU/2GiB. Each profile retains a separate exact command and
launch log. No benchmark score is accepted from the build profile.

Linux's firmware ramfb boots at a fixed 800×600. `--linux-desktop` replaces ramfb with a
virtio-gpu-pci device without virgl or 3D acceleration, allowing Linux KMS to
provide enough pixels for the matched 960×668 browser content viewport. This
is an explicit display-device difference. Ladybird must still use Skia CPU
painting; no accelerated browser painting or host browser is substituted.

Current user-directed performance profile is `--profile performance`:
**1vCPU/8192MiB**, now the default. The earlier2GiB profile remains explicitly
available as `--profile benchmark` solely to reproduce the retained OOM run.
The user requested8GiB to focus on performance rather than memory limits.
The original AluminOS completed result used2GiB; report this difference.
