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
Other profiles have not yet migrated to this GPT path. Native physical storage
on Mind still requires a controller driver after ExitBootServices; passing this
VM gate does not establish physical boot support.
