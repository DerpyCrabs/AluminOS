# Network-only QEMU/libslirp source review — 2026-10-26

Disposition: **Source approved within the existing finite x86 launch premise;
no consequential blocker found. Not native HTTPS runtime acceptance.**

Only this audit was written. No builds, tests, VMs, extra agents or commits were
run. The parent's first guest run `run.KMBbFQoI` was not rerun or inspected.
Review used current local source and retained build evidence, including direct
in-memory comparison/hash calculation of archived inventories. It did not
independently read or hash the live Spark2 executable or reconstruct the binary.
Concurrent author metadata and the larger uncommitted implementation are not a
historical diff proving that every unrelated file is unchanged.

## Artifact, source and configuration evidence

- `toolchains/qemu/slirp/build.sh:12-17,39-58` verifies the old binary, input
  packages and ordered patches, reconstructs sources, copies the resolved dtc
  tree, compares sources before/after, and preserves the old source/failure run.
  `evidence/provenance.txt:16-33` records the upstream commit, archive, three
  patches, exact Ubuntu arm64 libslirp 4.7.0-1ubuntu3.1 packages, old binary
  `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`,
  and both new copies
  `a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072`.
- Independently decoded `evidence/source-inventories.tar.gz`: all 74,996
  non-`__pycache__` entries match between old and new before/after inventories.
  The full old before/after inventories are byte-identical, as are the two
  `run.tY9hcEfe` inventories. All six inventory hashes match the retained
  evidence (old-after equals old). These are content/symlink inventories,
  not proofs of permissions, timestamps or binary/source correspondence.
  `inventory.py:1-14` and `compare-source.py:1-10` make that boundary explicit.
- Direct comparison of retained `old-config.status`/`config.status` shows only
  installation path relocation and `--enable-slirp`; `config-host.mak` changes
  only paths. `evidence/artifact-verification.txt:13-31` shows the two host
  header differences: CONFIG_SLIRP and discovered CONFIG_IASL. ADR0056:63-68
  identifies IASL as a qtest-only consumer, outside the built executable target.
  There is no source-inventory evidence of a CPU, TSC, device or firmware edit.
- `build.sh:25-28,47-52` selects the absolute static libslirp archive and builds
  only x86_64-softmmu. `evidence/artifact-verification.txt:9,33-47` records its
  hash, ELF dependencies, defined slirp symbols and archive linkage. This is a
  static libslirp binding, not a wholly static or hermetic QEMU executable.
- Independently hashed `evidence/qemu-roms.json` to
  `ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`.
  `rom-snapshot.py` is byte-identical to `xtask/snapshot.py` (SHA-256
  `82e06a313e2babd30187ac211381f96f27ee8ad7f70cff82811b63ee7d1d06f0`).
  Thus the retained manifest uses the actual parent format and unchanged pin.

## Parent selection and finite qualification

`xtask/src/main.rs:333-358` selects QEMU_NETWORK_ROOT/default
`qemu-tsc-deadline-slirp` and `qemu_network_binary` only for Network on x86;
other x86 cases retain QEMU_DEADLINE_ROOT/default `qemu-tsc-deadline-invtsc`
and the old pin. It hashes the run-local executable, makes it read-only, freezes
the ROM tree, verifies the existing manifest pin, and passes that tree via -L.
`xtask/dependencies.txt:14-20` agrees with the evidence. The v2 contract still
names f5f at `board/qemu-q35/launch-contract.txt:3`; the v3 network contract
names a958 at `board/qemu-q35/network-launch-contract.txt:3`.

The v3 CPU and modern NIC strings at `xtask/src/network.rs:3-4` match the paused
smoke. `xtask/src/launch.rs:54-91` admits exactly one user backend and one exact
NIC, checks the network CPU, then retains the base closed option/device policy
at lines 5-42. The contract at `board/qemu-q35/network-launch-contract.txt:4-38`
still requires one CPU, no remappers/passthrough/external device backends,
no hotplug, empty NIC ROM, untouched queues before kernel ownership, and the
finite ADR0044 firmware chain. In-process packet handling does not add a
passthrough device or authorize a DMA-domain inference beyond that premise.
The policy explicitly permits host/outbound networking; it is not host-only.

`xtask/src/main.rs:284-305` still authenticates network CODE separately.
CODE, pristine VARS and Limine identities in contract lines 31-33 agree with
`toolchains/firmware/pins.json`, dependencies and ADR0053:39-55. Source equality
supports carrying the existing TSC/RESET/WRMSR qualification to the derivative;
ADR0053:57-63 retains closed boot, no reset/resume/intervention and source/build
trust assumptions. Its unproved numerical wall-clock accuracy budget remains
unproved. This review does not promote that premise into a timing guarantee.

## Evidence limits and metadata qualification

`evidence/smoke.log:1-11` records the old backend rejection, new exact CPU/NIC
startup, `prelaunch`/`running=false`, actual user backend, libslirp table,
PCI 1af4:1041 and successful quit. `smoke.py:8-12,23-60` keeps -S throughout,
has bounded waits/response count and owned-child cleanup. It supplies neither
the production boot image nor OVMF execution: packet exchange, firmware handoff,
guest DMA/interrupt behavior, TLS and application success remain parent work.

One nonblocking documentation overclaim must not be inherited: ADR0056:90-95
currently says there is no private runtime search path and lists a retained
`slirp_version_string` symbol. The actual retained ELF record at
`evidence/artifact-verification.txt:42-45` contains a private RUNPATH and only
the three other listed defined symbols. Static linkage is nevertheless directly
supported by the archive link command and absence of a libslirp NEEDED entry;
`evidence/provenance.txt:34-52` resolves the other libraries from system paths
and records versions. Approval relies on the trusted Spark2 host-library
environment, not on absence of RUNPATH or on portability to arbitrary hosts.
No production binary rebuild is required for this documentation qualification.

Reviewed anchors (current snapshot):

```text
de78f7108f8c67b7575eac65fffae7dff2cc721f332e60b2cf1a49ea15073bb8  xtask/src/main.rs
56bd20bc500990f400703afd45cca0a549bccdc476d462e7825079768f2e496a  xtask/dependencies.txt
5d65ed6bebb05eb94959e377936705ccfb8cd8a0e01133207fa052f43b146a0c  board/qemu-q35/network-launch-contract.txt
539653728cc61a4b1bc8d5390c1b9f91932cb9117c38cbc67653c9965fc8b10e  adr/0053-boot-wall-clock.md
ea1241be43ed7fcb49dd739cc38a55bbbd9413db5e9cda44743b0c7a0a14bae6  toolchains/qemu/slirp/evidence/source-inventories.tar.gz
```
