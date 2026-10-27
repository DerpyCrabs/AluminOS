# Scoped ARM policy integration review

The corrected architecture check passed once on Spark3 (`-j8`), using:

```
CARGO_BUILD_JOBS=8 scripts/remote.sh arch-check --target aarch64
```

Retained checkout: `spark-3:/home/crab/Projects/AluminOS-runs/run.pMKKWJVl`.
`evidence/arch-check.log` records both the bootstrap source-policy pass and the
native-owned dependency-free contract pass. Source identities are retained in
`evidence/reviewed-source.sha256`. This check grants no new runtime acceptance.

## Direct source review

This review is independent of the authors of the historical ARM checkpoint.
Read ADR0093/0094 and existing `tests/arm-owned-views`, `arm-personality-tls`,
`arm-cxx-image` evidence, then inspected the actual changed unsafe contracts once.
The narrow browser descriptor changes were inspected directly as well; their
author is this reviewer, so that portion is not an independent author review.
The retained counts are exact ceilings, not spare allowance:

| Source | Ceiling | Scoped reason |
| --- | ---: | --- |
| ARM context | 11 | TP/FP register installation stays unsafe with live retained backing and nontrapping EL1 contracts; SP is a read-only numeric observation. Existing switch owns disjoint retained contexts. |
| ARM cxx_image | 11 | Bounded authenticated ELF/TLS/callback metadata; typed callbacks created only after comparing retained RO integer entries to checked RX addresses. Caller retains image and authenticates C ABI; startup CAS is once-only and rejects relocations. No guessed ARM resolver call. |
| ARM personality_tls | 7 | Checked variant-I geometry, authentic Frames ownership, Rust borrows end before genuine helper call; TCB and TP separated. Drop quarantines; only quiescent explicit reclaim frees. Exact helper/ELF/stack/canary provenance remains caller obligation. |
| ARM memory | 14 | Two wrapper/private-helper sites keep the prior extension contract; legacy numeric extensions cannot enter the owned-view VA window. |
| ARM mapping_owner | 8 | Private affine owner consumes Pages, checks root/control identity, excludes numeric callers, quarantines partial failure. Break-before-make completes invalidation on both phases/error paths; unmap inspects vacant reservation before returning backing or VA. |
| ARM runtime | 17 | Three owned-map calls are confined by the existing same-owner vector/mask guard, poison Runtime on failure and return backing only after checked retirement. |
| ARM interrupt | 33 | Additional exported IRQ-depth symbol and read-only MPIDR observation support a successfully installed foreground PE check. No numeric observation grants ownership; IRQ depth is checked before foreground use. |
| kernel main | 34 | One authenticated retained-owner call to shared owned-view smoke on bootstrap stack; errors terminate. |
| owned_view_smoke | 3 | Unsafe entry plus bounded volatile RO reads/RW write; backing aliases end before translation changes, no access survives unmap. |
| browser-services | 34 | Two new unsafe forwarding/helper function boundaries and corresponding explicit blocks share the original descriptor-copy contract; no foreign pointer is retained. URL parsing is safe and is not domain authorization. |
| browser-services tests | 20 | Three authentic owned descriptor test calls add no production unsafe capability. |

No questionable additional operation requiring runtime changes was identified in
this bounded inspection. The historical fixture/compile/foundation-guest limits
in those READMEs still apply: this registration is not a full ARM browser audit,
large-working-set proof or new hardware fault-probe result. Browser descriptor
changes still require independent author review before claiming that gate closed.
Zero-token ARM metadata/test files and the host Google acceptance test are
registered explicitly rather than granting a shared unsafe pool.

## Narrow host classifications and layers

Added three concrete test packages with only their actual dependencies, plus
`p384` to the TLS service dependency allowlist. Host classifications are exact
files: compile-only `personality/libc/runtime/abi/target.c`, the ARM stat test and
ELF assembly fixture; four retained entropy evidence sources; and five retained
wall-clock primary Linux sources. Their existing evidence hash manifests record
the pinned identities. No runtime directory or entire evidence subtree is exempt.
The target C file consists of compile-time ABI assertions against selected pinned
headers, not native dispatch implementation. ARM stat test architecture cfg is a
host test selection, not a cross-layer runtime branch.

Parent follow-up review: the origin-aware descriptor wrappers retain the exact
foreign-readable-range and allocator-mask preconditions. Both call one shared
copier; all output owns its bytes, zero-length ranges avoid dereference, nonempty
headers/ranges remain bounded, and no pointers escape into HTTP/DNS state. The
three new test calls borrow live local buffers/descriptors for the complete call.
The source review closes the author-independence caveat above; no further code
change or repeated passing suite was needed.
