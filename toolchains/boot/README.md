# GPT boot image

`image.py` exclusively creates a new regular image containing a FAT32 ESP and
an ext4 root copied from a regular input image. It cannot update an existing
disk or partition. Boot files live in `EFI/AluminOS`; a removable-media
`EFI/BOOT` entry is added only to this new, disposable ESP.

A future shared-ESP installer must restrict writes to `EFI/AluminOS`, preserve
other loaders and existing `EFI/BOOT`, and leave firmware BootOrder unchanged.
This builder is not that installer and must not be pointed at a physical disk.

The `ext4-namespace` runner boots the same GPT image twice. The first guest
creates the namespace; the second verifies persisted contents, links and
metadata. Both run the native owner/client checks with four CPUs. After each
shutdown, the host verifies all bytes outside the root partition are unchanged,
extracts the root for the independent namespace oracle, and checks e2fsck.
Neither guest has the original standalone ext4 oracle image attached.

```
scripts/remote.sh run --target x86_64 --case ext4-namespace --timeout 60
scripts/remote.sh run --runner spark-3 --target aarch64 --case ext4-namespace --timeout 60
```

Evidence is retained under `target/remote-evidence/<runner>/`; the runner's
invocation directory retains `boot-disk.raw` and `boot-disk.json`. Each boot
has separate serial logs, outcome, extracted root and host verification results.
Persistent application profiles (`profile-ext4`, `cxx-ext4`, `git-ext4`,
`browser-ext4`) and the VFIO browser runner also use GPT. Their fixture stages
package the retained ext4 contents with the current boot inputs; browser TLS
inputs can change between stages. This differs from the namespace gate above,
which reuses the identical GPT image without host writes between boots.
Runtime mounting requires the boot root GUID; it has no raw-volume fallback.

Native physical storage on Mind still requires a controller driver after
ExitBootServices; passing VM gates does not establish physical boot support.

## Verified VM scope

- Same-disk, four-CPU boot/write/reboot/read: Spark2 report `run.DRcMJDE9`
  (x86_64) and Spark3 `run.Z8QM3kwm` (aarch64).
- Upstream profile databases through the production partition mount: Spark2
  `run.YV68zsHy`, write and reopen with host oracle/e2fsck.
- Ladybird/A2000 in Mind's four-CPU VFIO VM: `run.E31p9R5s`, invocation
  `run-1794060831699169016-317222`. Both cycle outcomes verify profile write/read,
  rendered success pixels, GPU retirement, clean ext4 shutdown and SMP retirement.
  The outer report retains an artifact-transfer failure: root-owned GPT images
  were unreadable to rsync. Their ownership was corrected and the complete same
  invocation was recovered without another VM run. The runner fix is covered
  by host report `run.y65i68md`; the original failed report is preserved.

All report names resolve beneath `target/remote-evidence/<runner>/`. The inspected
second-boot scanout is `target/ext4-preflight/gpt-profile-read.png`. These results
verify virtual disk boot plus real GPU use, not bare-metal boot or physical
monitor observation. Physical media/controller work is deferred by the user
until a separate medium is selected; host disks and BootOrder remain untouched.
