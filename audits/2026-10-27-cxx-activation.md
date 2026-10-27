# First native C++ activation source review — 2026-10-27

Verdict: **no remaining consequential source blocker found for the finite x86 AK/URL entry after the diagnostic namespace correction**. Four exact unsafe-budget registrations remain pending below. This is not guest acceptance, browser readiness, recovery, or reclamation acceptance.

Only this audit was written. No implementation, builds, tests, policy checks, VMs or agents were run. Reviewed current root source, accepted prior owner/export audits, retained link experiments and read-only Spark2 evidence. Read the activation compile log once; it reports release completion in 16.93 seconds. Inspected its ELF with readelf and LLVM disassembly without executing it. The host GNU objdump lacked x86 support; LLVM inspection succeeded.

## Finding resolved during review

The original `kernel/src/cxx_guest.rs:92` emitted seven `CXX stage=...` records, while `scripts/test-cxx.py:15–16` admits exactly one line containing `CXX`. Every otherwise successful guest transcript would have failed acceptance. Parent changed only that stage literal to `AluminOS: native-startup stage=...`; inspected the correction. The exact joined-success record and strict parser remain unchanged. Fatal records still contain FAIL. No parser relaxation or fabricated success was introduced.

Parent also changed `kernel/src/main.rs:223–235` from capture `expect` to explicit ELF-error diagnostic, TEST FAIL, drain and failure exit. This retains fail-closed metadata validation; the missing executable response still fails. Both diagnostic changes postdate the saved activation build and must be present in the forthcoming guest build.

## Activation and ownership

- `main.rs:223` captures the authentic Limine executable file before takeover. `cxx_image::prepare` owns its bounded template, relocation bytes and callback address copies; no file borrow survives. The existing 1 MiB boot stack accommodates this bounded metadata contract. The loaded image remains in the permanent owned mappings. `cxx_guest.rs:33–41` black-boxes linker TLS/RELA/callback addresses, including aliased empty arrays; nonempty distinct section boundaries come from main's actual linker symbols.
- Main completes FP/unwind preparation and the component unwind smoke before Host creation and native HTTPS, then transfers the console into the diverging C++ path (`main.rs:561–566`). `cxx_guest.rs:141–154` masks setup, retains Prepared and resolves IFUNC before the genuine TCB helper or any constructors. Errors terminate startup; no resolver retry or partially admitted image reaches C++.
- The scheduler assigns identity before TCB construction (`cxx_guest.rs:155–173`); this is not a constant fake task ID. The actual ELF TLS template, compiled mlibc descriptor/helper, real Frames, fresh canary and exclusive stack feed the real TLS owner. `spawn_prepared` publishes that identity, then backend/name and TCB registration occur before dispatch (`:204–223`). The task is correctly registered as returning Rust, not a foreign task authorized to abandon Rust resources through ThreadExit.
- Real native Backend and Config are installed once (`:178–198`), with permanent writable argv/envp, actual allocator bridge, real empty input and diagnostic capabilities. The context callback short-circuits the installed CPU/IRQ predicate before Host foreground admission (`:57–59`). Output/entropy/wall callbacks contain no C++ entry or scheduler operation. Console mutation is confined to its atomic admission (`:61–70`); no mutable console reference survives into a C call or switch.
- Setup mask is dropped before dispatch. Scheduler switches actual FS, then the closure checks FS and invokes genuine TLS publication, followed by preinit/init, AK/URL entry, fini and return (`:209–217`). No runtime/backend mutable state borrow or locally acquired setup mask spans those callbacks or scheduling. The existing scheduler's temporary closure borrow is separate from Core/Slot ownership; it does not grant another owner access to the closure or stack. IRQ handlers remain the admitted assembly-only count/ack path, with no C++, TLS, FP or scheduling access; this narrow condition is material to initial publication, which runs after scheduler mask restoration.
- Fini executes with TLS and native services alive. Idle, joined Exit(0), restored dispatcher FS/FP controls and registry removal precede completion (`:225–235`). The 1 MiB stack is explicitly unguarded; its owner, genuine initial TLS, image, services and runtime are permanently retained. This is coherent for the one fixed finite entry. ADR0063 accurately excludes general browser threads, TLS reclamation, unload and C++ crash recovery. No broader hardening is requested here.

The backend/TLS/runtime source hashes remain those accepted by `2026-10-27-cxx-owner-source.md` and `2026-10-27-libc-exports-source.md`; their scoped review is not repeated.

## Genuine code and linker preconditions

`cxx_image.rs:66–162` validates the fixed ET_EXEC header, exact four LOAD ranges plus PT_TLS, original file translations, TLS bounds and the one allocated relocation table. Callback arrays are copied from the original file and checked against loaded RO bytes before typed slices. Relocations are frozen and preflighted in full before execution; only unique aligned RW destinations with symbol-zero IRELATIVE and RX resolvers are admitted. The one-attempt latch and collect-before-patch sequence at `:244–270` preserve terminal failure semantics. Numeric RX membership alone is explicitly not a code/ABI proof.

The actual M2DU7TG7 ELF independently inspected here has SHA-256:

`5feb0fef8ae25278cd562d98357c86f78f52b90c0b953279634f3e636f653dda`.

It has five program headers, contiguous RW/RX/RO/RW LOADs and PT_TLS filesz=0, memsz=0x23c, align=8 at `0xffffffff82d55000`. Its sole relocation patches `0xffffffff82d54ec8` using `__mlibc_resolve_strcmp` at `0xffffffff80238780`. The resolver disassembly contains CPUID-gated XGETBV feature selection, image-cache writes and address returns; no calls, allocation, FS/TLS access, stack-canary access or unwind path. Returned implementations are in RX; cache and slot are in RW. This independently renews the genuine resolver precondition for the actual activation ELF, rather than relying only on the earlier layout fixture.

Actual TCB construction disassembly uses initialized SSE and direct memset, without preexisting TLS/canary access; publication reads FS:0, validates TCB fields, calls initStackGuard, writes the canary and publishes readiness. Its current source/helper pin agrees with the accepted TLS contract. Any changed native inputs or resolver set require renewed code inspection; the numeric parser cannot establish these properties.

`linker.ld:15–16` places libc++ override code and IPLT in RX. `:41–49` gives RELA its own output section and puts page padding in a separate section, preserving its 24-byte entry size. TLS template/TBSS and ordinary BSS remain separate. Earlier first-link LTO early-fatal and second-link RELA-padding failures remain historical evidence; their zero link exit statuses do not establish correct activation. The final 3KF layout/strong-symbol experiment is also only a link experiment, not the wired guest. M2DU7TG7 is the actual wired compile, still without guest execution evidence.

## Harness and inputs

`native-inputs.py` obtains twelve distinct archive names from the recorded group, validates nine original pins, three section-replacement pins and the real allocator bridge, checks source and copied digests, then freezes the output and records provenance. `kernel/build.rs:42–67` restricts Cxx to x86, takes that list, retains five actual native roots, links the archive group and bridge, and rejects undefined symbols. There is no stub backend substitution. The build script relies on the provisioner's trusted pinned directory; it is not itself an independent hash authenticator for arbitrary manually supplied ALUMINOS_CXX_INPUTS.

Cxx inherits Network via Cargo features and ImageCase::uses_network. The xtask preserves the exact CPU/device/firmware launch, v3 modules, HTTPS nonce/server evidence, clock and QMP checks, display/process acceptance and retained actual kernel. `xtask/src/main.rs:495–505` adds the CXX parser without replacing an existing failed verdict. The parser requires canonical positive bounded fields, one exact completion record after HTTPS and before DISPLAY/PASS, and rejects FAIL/truncation/duplicates. The source emits success only after actual return and join. Stage records now use a separate namespace. The fields report constructor count and TLS extent, not independent proof of each callback's effects; actual guest evidence remains necessary.

## Exact unsafe ceilings and remaining registration

Counts use only the `code_only` function extracted from `scripts/arch-check.py`, then its unsafe-keyword rule. No policy checker or tests were executed. Comments/literals are masked; macro expansions are not recounted at call sites.

| File | Exact count | Current budget |
| --- | ---: | ---: |
| kernel/src/cxx_guest.rs | 27 | missing |
| arch/x86_64/cxx_image.rs | 15 | missing |
| kernel/src/main.rs | 32 | 30 |
| tests/cxx-image/src/lib.rs | 0 | missing |

Cxx guest's 27 sites: extern blocks 15/118; raw reads 55/68; unsafe impls 113/116; run contract 136; blocks 150/152/155/158/171/178/191/202/203/209/210/212/214/216/221/222; two blocks at 227; blocks 230/231. The helper's 15 match the prior fresh helper audit. Main's diagnostic edit adds no unsafe site. `kernel/build.rs` stays zero. Export macro unsafety is already counted in the runtime definition, not charged again as expanded guest tokens.

At final source inspection the previous backend/TLS/runtime and supporting test budgets, IRQ/Host/scheduler adjustments and layer registrations are present. Kernel now permits personality/libc/runtime; runtime and cxx-image/backend/TLS/foreign-context test crates have layers with their declared dependencies. The parent reports a Spark2 policy-only run at `cxx-policy.KJoG3Dcv` with only these four pending budget entries; this review does not claim to have run that check. Register exactly the four values above before acceptance, then obtain the actual guest result. No wider budget increase is supported by this audit.

## Reviewed source identity

```text
037e2ec22932dc0d01edcef0a5c198c009ad54d57ccbbb5257a48c4ef72939ad  kernel/src/cxx_guest.rs
0e6474ec953b00b674410b3c4a3ec32277c83acdc0bb7538d9ade8c562ad431c  kernel/src/main.rs
2c31258565bc23918b1559eaa80f89bf3f614b2470d168888bed4017281c2810  arch/x86_64/cxx_image.rs
041fa3de045f9cc76972c362847702d0924e5ae2a499c7ec398dd474beb6581c  arch/x86_64/linker.ld
87b1c2f6a7ad8fea3e144490ecbde4c388abd29e6436d9d8ff10324fb66f01b2  kernel/build.rs
0fda70dd8249fd92e784fa6ec828affa7dd4fb54b53a54fc71bf263d7af26407  scripts/test-cxx.py
8d5de1edff6db8554c90f2d64f1dceba7d9f58da2575e63d32fb5c745718915d  toolchains/cxx/native-inputs.py
```

Saved activation compilation used cxx_guest `fb5e856a1af954277149f1658dd65ef0350a96dc02d4aba0149ca78c09b33f80` and main `a8bb1ffd23e0f5072fac24bbba5395b9c42a493b719d037155c42625ebc1f354`, before the two reviewed diagnostic changes. Do not describe that compile as compilation of the final diagnostic source or as a guest PASS.
