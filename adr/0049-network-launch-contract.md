# ADR0049: Separate closed x86 network launch contract

Status: implemented and focused host tests passed; parent integration and x86
runtime acceptance pending.
Date: 2026-10-26.

## Decision and frozen API

Keep the existing v2 input contract and `validate_base` unchanged. Add the
separate `board/qemu-q35/network-launch-contract.txt` v3 declaration and these
public APIs in `xtask::launch`:

```rust
pub fn validate_network(arch: Arch, args: &[String]) -> Result<(), &'static str>;
pub fn network_contract() -> &'static [u8];
```

`contract(arch)` still returns the existing board contract, never v3. There is
no case selection, artifact selection, marker change, proof minting or production
routing in this change. The network validator rejects non-x86 architecture,
requires exactly one exact NIC/backend pair, removes only that pair, and delegates
the rest to the unchanged base validator. Argument order is not authority;
property spelling/order inside the two strings is deliberately exact. Duplicated
properties, omitted ROM suppression and even equivalent extra backend settings
are rejected, not normalized.

The additional arguments are exactly:

```text
-netdev user,id=net0
-device virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=
```

The base `-nic none` remains mandatory to suppress default NICs. Existing fixed
boot drives, block device and debug exit remain required; the existing optional
paired keyboard/tablet and std VGA configuration remains permitted exactly as in
the base policy. Extra devices, backends, NICs, ROMs, configuration injection,
remappers, passthrough and topology-changing arguments remain rejected. This
validator checks argument structure, not the bytes at the accepted absolute boot
paths. Artifact/media authentication remains a separate mandatory parent duty.

## Network boundary and host endpoint

Choose **no restrict flag**, with the backend string exactly `user,id=net0`.
This is an explicitly host-and-outbound test network, not a host-only sandbox.
No forwarding rules, external scripts, TAP, socket, vhost, vhost-user or physical
passthrough backend is permitted. The built-in emulated PCI NIC uses in-process
libslirp as a packet backend; that is distinct from an external device/DMA
backend. `external-device-backends=none` does not prohibit this in-process packet
path and does not confer guest DMA admission authority.

The intended guest destination is real host HTTPS at **10.0.2.2:8443**, with the
host test server listening on loopback port 8443. The network uses QEMU usernet
default addressing; the parent must configure the native guest address/routing
and test-server certificate trust accordingly. It must retain the actual server
command, certificate/response identity and native guest exchange as runtime
evidence. Neither a host-side curl nor firmware HTTP/PXE nor a shared-file
response substitutes for that exchange.

[QEMU's primary invocation documentation](https://www.qemu.org/docs/master/system/invocation.html#network-options)
describes the default host address and says restriction blocks host contact and
outbound routing. We choose the unrestricted test-network option, rather than
asserting a pinned libslirp exception for host reachability under `restrict=on`.
The pinned executable's actual HTTPS route has **not** been exercised here;
that remains a parent acceptance gate, not a claim established by argument tests.

## Exact history and provenance

The source premise is [the independent network firmware review](../audits/2026-10-26-network-firmware-source.md)
and [ADR0044](0044-ovmf-without-virtio-net.md). v3 binds the new CODE SHA256
`6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4`.
Pristine VARS remains
`5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.
QEMU `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`,
complete ROM manifest `ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`
and Limine `8a7214bfd8b9a044b780f1e71b2752dc12ecc25c06b9cf39ac6a0a341c802282`
remain unchanged. CODE is a newly built identity supported by the retained source,
patches, toolchain and emitted inventory, not official-binary equivalence or a
reproducible-build claim.

Both input and network queues are declared never initialized before the kernel;
firmware runtime reconfiguration for both is absent. These are closed historical
premises, not inferences from a zero status register. Modern network identity is
1af4:1041. The explicit empty NIC ROM is mandatory because the pinned NIC's
otherwise-default EFI ROM is a separate consumer. The std VGA legacy-ROM/no-CSM
qualification remains unchanged. Fresh pinned VARS, closed generated read-only
FAT, fixed Limine/configuration, no external EFI/media, no boot intervention,
immutable configuration and no hotplug are mandatory. Post-boot input injection
cannot authorize firmware intervention.

## Actual verification evidence

Only Spark2 was used, in the fresh isolated directory:
`/home/crab/Projects/AluminOS-runs/network-contract.AKJWRieS`.
No local compilation/tests, guest VM, ARM target build or subagent was used.
The runner is an ARM host; these are native host Rust tests of x86 launch
arguments, not an ARM guest build. One assertion checks rejection of the ARM enum
with x86 arguments; the old mixed-architecture test was filtered out.

The exact command for both red and green runs was:

```sh
PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=8 \
  cargo +nightly-2026-10-26 test -p xtask --test launch network_contract -- --test-threads=8
```

Retained runner logs: `red.log` and `green.log` in that directory. Tests were
written first. Red exited 101: missing `validate_network`/`network_contract`
(E0425) and missing new contract include, 11 compiler errors total. This is an API
compilation red, not a claim of executed failing assertions. After implementation,
green exited 0, compilation finished in 0.39 seconds, with this actual output:

```text
running 5 tests
test network_contract_binds_distinct_history_and_artifact ... ok
test network_contract_accepts_exact_pair_without_weakening_v2 ... ok
test network_contract_rejects_nic_property_changes ... ok
test network_contract_keeps_base_requirements ... ok
test network_contract_rejects_other_backends_and_extra_options ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s
```

Coverage includes v2 acceptance of its original x86 arguments and rejection of
the network extension, exact new pins/history, missing NIC/backend, omitted/changed
ROM, duplicate properties/devices/backends, altered MAC/mode/id, alternate network
backends, forwarding, extra network/control arguments and inherited base checks.
These tests establish parser policy only, not firmware history or guest networking.

## Next parent wiring

Add a separate x86 network image case selecting this exact firmware variant,
pristine VARS and v3 bytes together. Authenticate the complete closed chain before
memory reuse; preserve the old v2/input route. Extend exact guest marker/capture
and private proof minting for v3, retaining input authority where needed and
keeping v2 incapable of granting network authority. Require the requester-specific
network claim, observed bounded reset completion and verified BME clear before
BAR sizing/admission through the existing authentic Domain path. Then retain the
exact launch and native x86 NIC/packet/host HTTPS evidence on Sparks. No activation
or acceptance is implied by this implementation.
