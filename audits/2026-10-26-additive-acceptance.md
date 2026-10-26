# Focused additive mapping acceptance — 2026-10-26

**Verdict: approve the finite additive-mapping integration tranche.** The retained ARM and x86 display guests close the focused runtime conditions in `2026-10-26-additive-integration.md`: real alias publication, duplicate rejection and recovery, actual-root inspection, surviving display and retained frame, and optional ACPI retention after takeover. This is not whole-goal, M1, IRQ/timer/backend, platform, personality, general MMIO, SMP, unmapping or reclamation acceptance.

This independent acceptance review read the source audit, `2026-10-26-additive-runtime.md`, current relevant source, saved guest/host evidence and retained remote linked ELFs. Only this audit was written. No builds, tests, VMs, source changes, agents or commits were performed. Previously reviewed frame ownership and source authority/publication contracts remain prerequisites, not newly broadened claims.

## Exact evidence and source identity

Reviewed local evidence under:

- `target/remote-evidence/spark-3/mapping.oOfxgqoq/logs/run-1793026758950071540-3708733/`, case `aarch64-display-1793026769767612594-3708733` (virt/KVM).
- `target/remote-evidence/spark-2/mapping.ZKM0jUh6/logs/run-1793026760155524804-3175777/`, case `x86_64-display-1793026770872873624-3175777` (q35/TCG).

Independently compared every manifest-listed file with the current checkout. Each run manifest is byte-identical to its case manifest. All listed current files match SHA-256 except the two-line host wrapper correction and snapshot-only `PROJECTION.txt`, absent locally. Read the latter on Spark3: it explicitly excludes unintegrated IRQ crate/modules/test and C++ personality/toolchain without changing consumed source. These comparisons do not certify extra, excluded current files.

Both runtime manifests and current source agree on these implementation hashes:

| File | SHA-256 |
| --- | --- |
| `kernel/src/main.rs` | `3023996c1cebeeef7c66ed370537bffaaf576c1bde845a0838ba478b58e02745` |
| `kernel/src/boot_store.rs` | `7b7b24c0cc0a82c49b5acce4411e9bf68c3fca52d75e83fb24c7d944d4c598c3` |
| `kernel/memory/src/tables.rs` | `10ce63039998de7cdc70456a41ece4e8d22fe9c3973170ebf89190b5ecdcd87a` |
| `arch/aarch64/memory.rs` | `989fdb3236254410a72164c41bc48636490b4f91ace5679ec2b272e4e860cb08` |
| `arch/x86_64/memory.rs` | `e9a04c644cd1a7e21724f9ab5be12e37d1848780fb8d88fae9692956fd6e7de2` |
| `firmware/acpi/src/lib.rs` | `0ef0cb01ecfc15fe1b138a8f4e81a45f83da0ceaa7a6a433aae98841f70a5c81` |
| `firmware/acpi/src/interrupts.rs` | `960cf466e22e3538a184439a2232ee5d48762f7cfbd3a18d8737304d013ccbd0` |

The source audit itself also matches the runtime manifests. Both MAPPING documents match and replace the obsolete mandatory 256 KiB/caller-refactor wording with the approved 512 KiB decision. Their earlier production-frame measurements must not be mistaken for the final display-build frames below.

## Guest outcomes and coexistence

Both case records say `result=Ok(Pass)`, `exit=Some(0)`, `timeout=false`, with screenshot checked and QMP quit requested and acknowledged. QMP records contain successful screendumps and host-requested shutdowns; no guest shutdown is inferred. Each saved display check verifies seven exact RGB samples at 1024×768. Independently hashing both PPMs gives `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, exactly the previously visually reviewed panel image. Panel acceptance here uses that byte identity and saved scanout checks; no new visual inspection is claimed.

Both serial logs contain `MAPPINGS add/reject/recover/readback=ok`, followed by display readiness and `TEST PASS`. Re-read `mapping_smoke`: two genuine permanent one-page leases back `0x40000000` and `0x40001000`; the first addition succeeds, its duplicate fails, and the second addition succeeds afterward. Roots remain unchanged. Volatile writes/readbacks cover both ends of both aliases, then corresponding HHDM bytes are checked without overlapping live slices. The success marker follows all these assertions. The exact reviewed architecture implementations perform fresh actual-root capture and strict inspection before returning success. This supports actual publication/readback, not merely marker presence or a cached root comparison.

Main retains a separate page filled with `0x6d` across mapping additions and drawing through the original display resource, and checks its entire contents before display success. Serial also confirms RAM filesystem operations, two component recovery cycles, component restart and frame allocation/reuse. This closes the bounded coexistence gate using the previously reviewed frame-ownership contract.

After takeover, volatile ACPI checksum rereads pass on both guests. ARM reports four MADT records with GTDT and IORT present; x86 reports eight with both optional tables absent. Current source checks every retained optional table's checksum, parses MADT and parses GTDT when present before emitting these records. This accepts optional retention/presence/absence and bounded parsing only; it does not validate controller access, timer operation or an IORT DMA domain.

## Final linked stack evidence

Read-only `llvm-objdump -d --demangle --no-show-raw-insn` inspection used the retained display ELFs in each remote checkout under `target/xtask/logs/<run>/build/<arch>/display/cargo/<target>/release/aluminos-kernel`, exactly the build locations recorded in the case commands. No rebuild was performed.

| Frame | ARM bytes | x86 bytes |
| --- | ---: | ---: |
| `kernel_main` | `0x20520` (129.28125 KiB) | `0x34888` (210.1328125 KiB) |
| `Active::extend_mapping` | `0x11bb0` | `0x12188` |
| `Active::publish_extension` | `0x17650` | `0x17bf8` |

These include saved registers; x86 excludes the call's return address. ARM main is `0x60 + 0x20000 + 0x4c0`; x86 main is six pushes plus `0x34000 + 0x858`. The backend frames match the prior review. The final display mains differ from the earlier production main frames (`0x202f0` / `0x2d7b8`), especially x86; those old numbers are not final guest measurements.

`kernel/src/main.rs:51` requests `512 * 1024`. Independently inspected both ELF `.requests` sections: the stack request contains little-endian `0x80000` at `0xffffffff80000158`. With the previously reviewed backend nested bound below approximately 192 KiB, rounded main-plus-backend totals remain below approximately 322 KiB ARM / 403 KiB x86, leaving over 109 KiB even on x86 for the smaller callers/reporting paths. Successful real guests corroborate this bounded path. Neither the prologues nor the request establish a formal whole-program stack maximum or independently measure the loader's allocated extent.

## Original failures and separate host correction

**Both original aggregate invocations remain failures.** Their retained `host-result.txt` files record cargo-test exit 101. Guest `Ok(Pass)` results do not turn those aggregates into passes.

The parent's runtime record attributes the original compiler failure solely to missing `crate::boot_memory` in the `owned_store` host wrapper. Independently verified the exact correction: removing the first two current lines (`#[path = "../../src/boot_memory.rs"]` and `mod boot_memory;`) reproduces each original manifest's wrapper hash. It imports the real production module; it is not a stub or production change. The corrected wrapper hashes to `f84c2b831d61289bfcf44b17b6f353b2e951aa07a9ac40541b9d45a796a25af7`, matching Spark3. The original compiler stderr was not present in the inspected local session logs, so that diagnostic attribution remains explicitly from the parent record rather than a claimed independent reread of stderr.

Read Spark3's separate retained `host-corrected.log`: the pinned-nightly `xtask host-test` completes the Rust suites, Python checks and final bootstrap policy check. In particular, both owned-store tests, five generic extension tests and all three mapping tests through the real architecture encoders pass. No guest-consumed source changed, so no guest rerun is needed for this host-only wrapper repair. The separate corrected host pass closes that regression without rewriting either original aggregate outcome.

No blocking finding remains for this finite tranche. Ongoing IRQ/platform/personality work and whole-goal acceptance remain outside this verdict.
