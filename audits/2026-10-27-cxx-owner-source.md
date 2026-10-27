# Focused C++ owner source review — 2026-10-27

Result: **no consequential source blocker found in the reviewed scope**. This is
not guest acceptance, a policy/unsafe-budget pass, or approval of the unfinished
runtime exports or forthcoming C++ boot integration.

Reviewed ADR 0055/0058/0059/0060, the frozen backend and TLS owner, scheduler
PreparedThread publication, x86 constructor/TLS linker layout, IRQ context
tracking, BootstrapHost foreground admission, and the relevant NativeServices
contract. Inspected existing Frames, filesystem and context-switch implementations
where these contracts depend on them. Only this audit was written. No builds,
tests, VMs, remote executions or delegated agents were run.

## Source findings

- **Identity and ownership:** `kernel/scheduler/src/lib.rs:30` keeps prepared
  identity and scheduler ownership private and non-cloneable. `:286` assigns from
  the existing checked, non-recycling identity generator without borrowing Core;
  `:299` rejects another scheduler's token before publication. `:314` publishes
  the assigned ID. Capacity is deliberately checked at publication, not reserved
  by preparation. Failure disposal still requires the documented caller setup/drop
  allocation mask (`:240`, `:289`); the new API does not remove that obligation.
  `kernel/src/personality_backend.rs:296` makes live scheduler membership and
  foreign-entry classification explicit unsafe registration obligations. No
  constant task identity or borrowed ephemeral Thread object is substituted.
- **Allocation and foreign ownership:** backend page allocation (`:346`) obtains
  actual zeroed Frames pages; the temporary mutable slice ends before the raw
  pointer escapes. NativePages and OwnedFile destruction (`:229`, `:241`) mask
  resource release. Backend prepublication disposal (`:329`) destroys its store
  and wait entries under the mask. The filesystem store is private, and file
  capabilities retain its Rc plus object index (`:234`); there is no reachable
  unlink/replacement path invalidating the current path-based identity. Relative
  lookup stays inside that same private store and masked borrow (`:142`, `:388`).
  This reasoning does not extend to a future mutable namespace API.
- **Scheduling boundaries:** `kernel/src/personality_backend.rs:436` ends the
  registry borrow and backend mask before scheduler wait (`:444`). The owned Rc
  pins the token; registration users count calls until return, including already
  woken tasks. Release and final Rc destruction are masked (`:445`). Wake does
  not schedule. Yield and exit hold no registry borrow or backend mask across
  the switch (`:460`, `:463–471`). Scheduler wait compares and publishes under
  its transferred mask (`kernel/scheduler/src/lib.rs:507`); its Core borrow ends
  before switching. Foreign exit remains conditional on upstream cleanup and
  no abandoned Rust resources, as documented by the unsafe construction contract.
- **TLS:** `arch/x86_64/personality_tls.rs:42` validates all 18 descriptor fields
  against the compiled pin. `:88` rejects unsupported first-byte offsets,
  malformed alignment, overflow and invalid segment sizes. The TLS-to-TP span
  is rounded by TLS alignment; additional TCB alignment goes before TLS
  (`:99–101`), preserving local-exec offsets when TLS alignment is below eight.
  Allocation also accounts for virtual alignment padding (`:189`). All slice
  borrows end before genuine C++ construction (`:204`); subsequent bounded raw
  writes match the descriptor's i32 TID and LP64 stack fields. The actual helper
  initializes self/keys/DTV and returns validation errors before construction
  (`personality/libc/sysdeps/aluminos/glue.cpp:85`). Owner drop retains backing;
  explicit reclaim (`personality_tls.rs:237`) requires completed teardown and
  exclusion of all saved/current TP references.
- **Linker and IRQ boundary:** `arch/x86_64/linker.ld:27` retains lifecycle arrays
  and sorts numbered init/fini priorities; `:50–62` separates the TLS template
  and ordinary BSS, exports its bounds/alignment and supplies PT_TLS. Final-image
  metadata authentication remains the caller's obligation. In
  `arch/x86_64/interrupt.rs:122–148`, the depth updates use no general register;
  all handler-clobbered GPRs are pushed/popped and IRET restores interrupted
  flags. No calls, SIMD/x87 instructions or FS changes occur. The context query
  (`:47`) rejects uninstalled/wrong-CPU/nonzero-depth cases in the admitted
  single-CPU xAPIC environment. `kernel/src/acpi_host.rs:468` uses the same atomic
  admission as Host mutation, returns false on busy, and releases admission after
  a short shared read; poison and deferred SCI/work callbacks are rejected.
  The parent must short-circuit the architecture query before the Host query.

## Exact unsafe inventory

Counts are Rust `unsafe` keyword sites in code, including unsafe attributes;
comments are excluded. The parent-change counts below cover the requested
additions only, not unrelated pre-existing unsafety in those files.

| Scope | Count | Sites/categories |
| --- | ---: | --- |
| Entire `kernel/src/personality_backend.rs` | 10 | Four unsafe functions (211, 271, 296, 309), two unsafe impls (224, 340), four blocks (229, 241, 333, 471) |
| Entire `arch/x86_64/personality_tls.rs` | 5 | One extern block (140), two unsafe functions (178, 237), two blocks (209, 239) |
| PreparedThread/prepare_thread/spawn_prepared addition | 0 new | Existing Context::initialize unsafe block is retained |
| IRQ foreground/depth addition | 1 new | `#[unsafe(no_mangle)]` at interrupt.rs:43; no added unsafe block |
| Host foreground query addition | 1 new | Shared State read at acpi_host.rs:474 |
| Linker script | 0 | No Rust sites |
| **Production additions in this focused review** | **17** | Excludes runtime exports and forthcoming boot integration |

Backend helper tests, TLS arithmetic tests and foreign-context tests have zero
unsafe sites. The prepared-identity test adds one unsafe Scheduler acquisition
at `kernel/scheduler/src/tests.rs:6`. Saved compile fixtures contain one unsafe
block for backend construction and one unsafe function-pointer type for TLS,
respectively; these are not production additions.

## Saved evidence and limits

Read the saved backend seven-test green log and x86 compile/object/export logs;
TLS five-test green log, compiled descriptor and x86 check; prepared-thread
nine-test green log; cxx-layout fixture source and PASS log; foreign-context
two-test green log, release link result and live IRQ disassembly. These support
the limited claims above. Host helper/model tests do not execute production
Frames ownership, real futex context switching or C++ TLS activation. The linker
fixture covers initialized TLS, TBSS-only and empty variants, but does not
authenticate the forthcoming actual C++ final ELF or its resolved TPOFF uses.

The backend and scheduler hashes match the backend evidence's tested.sha256.
The current Host and NativeServices hashes differ from that saved compilation,
so that result is not a compile claim for the entire current tree. Export symbol
presence is recorded historical evidence only; export semantics were not reviewed.

Reviewed source SHA-256:

```text
a7da4096cbbf731d62741897edd60444b38583104312177acab40cfc786a03ef  kernel/src/personality_backend.rs
b9d7f7a313919571910c782eb9969f562859de75426c4db452a4ac0cec789020  arch/x86_64/personality_tls.rs
d17d6220bf20a1be231836def91cf8ea594860b25374141375dad0b6a16041d6  kernel/scheduler/src/lib.rs
fa6d09cef08633b84fc1abde5635677c236240baecc29155921cbc7ef09b3989  arch/x86_64/linker.ld
a888ab4b923edd21d07f6c59308512674e0110cfb5f4aea6f6c6bc3f3e17352e  arch/x86_64/interrupt.rs
c9d9731d49528ffb0cd8b7d7b39488ee0743178293b78d218ba4ac8414490513  kernel/src/acpi_host.rs
420e02c8803f711f46a29d9598a6310f7b13e9b116f366e8246ed093b575317b  personality/libc/runtime/src/native.rs
```

Actual initial-thread publication, authentic final TLS metadata, FS installation
and readiness ordering, constructor execution, fatal rollback, foreign teardown
and off-stack reclamation remain upcoming parent integration work. Their absence
from these deliberately separate owners is not reported as a source defect.
