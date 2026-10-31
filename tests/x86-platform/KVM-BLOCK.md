# Disposable modern block acceptance on mind/KVM

All five existing x86 block profiles pass on mind with512MiB/one CPU and the
accepted native QEMU/loader/library/ROM closure. No driver change was needed.

| Profile | Actual guest/host outcome |
| --- | --- |
| `block` | First/last sector reads, bounds rejection, Busy ownership, write/reread; exactly sector17 changes |
| `block-ro` | Write rejected before submission; all65536 bytes unchanged |
| `block-short-used` | Actual DMA then injected513→512 completion length; sticky Device rejection and retained frames |
| `block-bad-used-id` | Actual DMA then injected0→1 head identity; sticky Device rejection and retained frames |
| `block-timeout` | Actual DMA then suppressed completion observation; bounded Timeout rejection and retained frames |

Each negative leaves the entire test disk unchanged. These are guest observation
injections, not claims that QEMU produced corrupt metadata. All guests exit33
through the existing debug-exit gate, with no owned process left. The
transitional1001 boot disk remains read-only and unclaimed by the native driver;
runtime I/O uses the distinct modern1042 test disk. No personal disk or service
is used.

The host harness requires the assigned mind/x86 checkout, verifies the accepted
bundle manifest `2a5db285…`, queries actual enabled/present KVM, records CPU/PCI,
uses private QMP sockets and creates a fresh64KiB disk with exclusive creation.
It checks ordered exact native evidence, whole disk bytes and unchanged boot
files. Four executable controls reject conflicting/duplicate/missing evidence,
wrong observation/retirement scalars, extra disk changes, unknown profiles and
wrong firmware before packaging.

The first attempt correctly stopped before VM creation: the desktop bundle's
no-net OVMF does not match the original block contract. The final packages carry
the original firmware from Spark2 `/usr/share/OVMF/OVMF_CODE_4M.fd`, authenticated
as `ad23261d43116abc3747d59a7837fbf578c9586a8993f4eeba064cd07eccb083`.
Pristine VARS remains `5d2ac383…`. The pinned firmware/QEMU reset source excerpts
are included and checked. No bundle or system firmware was modified. Native KVM
emulator/CPU substitutions relative to historical ARM-hosted TCG are explicit
in every `inputs.json`; no old emulator hash is asserted for the actual run.

Build-only source and logs remain on Spark2 at
`/home/crab/Projects/AluminOS-platform-cross-20261031-d4420fc8`.
Five fresh `run-*` invocations are named in each packaged image manifest under
`target/block-images02/`; they preserve sources, provenance and exact commands.
Builds used two jobs; no x86 test/guest executed on a Spark. No local executable
test ran. Later app/scheduler integration was not substituted into these images.

Mind execution/source tree:
`/home/crab/Projects/AluminOS-platform-20261031-d4420fc8`.
From that tree, with fresh output names:

```sh
python3 -B tests/x86-platform/test_kvm_block.py
python3 -B tests/x86-platform/kvm_block.py run target/block-images02/block \
  /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  artifacts/platform/NEW-RUN/block
```

Repeat for the other four explicit image profiles. Build-only packaging uses
`kvm_block.py freeze CASE INVOCATION DESTINATION --code PINNED-CODE.fd`.
Raw run data, before/after disk hashes, retained helpers and manifests are under
`artifacts/platform/kvm-block02/`; `summary.json` binds all five results/images.
`final-readonly-checks.json` also replays the final source's firmware/FAT checks
against these unchanged archives; no extra VM replay was needed for those
post-run-only checks. Controls: `artifacts/platform/block-controls02.log`.
The refused initial attempt and earlier packages remain intact.

This qualifies the existing disposable driver path, not a persistent filesystem,
new storage device support, application storage integration or a performance
comparison.
