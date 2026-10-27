# Scoped native C++ runtime review — 2026-10-27

Verdict: **no consequential blocker found to finite acceptance of the real x86-64 AK::String/URL entry, its initial TLS/constructors, fini and joined return in the retained guest.** The original aggregate failures remain failures. This does not close the original main/full goal or accept a browser, ARM execution, general foreign lifecycle, reclamation, recovery or performance.

Independent review of local retained artifacts, hashes, source and actual ELF disassembly only. Only this new audit was written; no implementation edits, builds, tests, VMs or agents were run. The earlier owner, exports, activation and lifecycle-layout source audits remain the contract baseline.

## Exact evidence identity

Paths below use these aliases, relative to the repository:

- `B = target/remote-evidence/spark-2/cxx-layout-fixed.wJWHmabR`
- `R = B/logs/run-1793050498457346868-3722575`
- `G = R/x86_64-cxx-1793050518172022126-3722575`

The inspected kernel is **`R/cxx-kernel.elf`**, not an earlier link experiment. Its independently computed SHA-256 is `43d8f63c28e91c5a91889915815cf8ce57aa01349fe84ec92385821db985324d`, exactly `G/image.sha256:1`. Invocation and guest source manifests both hash to `30eaeea5ef5505a0b8efdcb4cb3d4faf4e7e726acc897d0744aa735ab0231cb0`, also recorded in guest provenance. These are retained harness provenance, not independently signed or reproducibly rebuilt evidence.

All twelve retained archives and allocator-bridge.o match their `R/cxx-inputs/inputs-manifest.json` hashes. Independently compared those hashes with the nine original archive pins, three section-replacement pins and bridge pin. All match. The four pin/recipe evidence files also match both `cxx-inputs/provenance.json` and the source manifest. In particular, native entry archive is `bf42b6cb23ceb626b846d52ce83fc32d29e1e1b51f28df8479941ec18d0ce946`. `toolchains/cxx/native-inputs.py:20–46` selects those exact pins; `:55–68` checks original/copy hashes and records inputs. `kernel/build.rs:42–66` restricts the integration to x86, retains genuine entry/TLS/libc roots, links the group plus real bridge and rejects undefined symbols.

The following inspected current sources exactly match the frozen manifest:

```text
037e2ec22932dc0d01edcef0a5c198c009ad54d57ccbbb5257a48c4ef72939ad  kernel/src/cxx_guest.rs
0e6474ec953b00b674410b3c4a3ec32277c83acdc0bb7538d9ade8c562ad431c  kernel/src/main.rs
2c31258565bc23918b1559eaa80f89bf3f614b2470d168888bed4017281c2810  arch/x86_64/cxx_image.rs
6a3d1d9d886b694a951303baa56e2effdf40b755e96112ef445899d0506209c2  arch/x86_64/linker.ld
fa7ca02fdd4e4de8218a0163ce5c694171cace9f50d93bc0650f3c7a1afe60aa  personality/libc/native-entry/entry.cpp
0fda70dd8249fd92e784fa6ec828affa7dd4fb54b53a54fc71bf263d7af26407  scripts/test-cxx.py
0f53a8a0841f3c279693eb24483e434077e6639bc0627ba590fa7203e252eec6  scripts/test-kernel-layout.py
```

Also hash-compared manifest-listed runtime/src, sysdeps and scheduler/src files, backend, context, TLS owner, kernel build script, native input provisioner, xtask main/lib, budgets and layers: no mismatch. Acceptance attaches to this snapshot and these inputs, not unfinished sibling work in the current checkout. The corrected stage namespace is included.

## Real ELF and execution chain

Readelf inspection establishes ET_EXEC with four page-aligned LOADs (RW/RX/R/ RW) and PT_TLS. RX is `[0xffffffff80001000,0xffffffff80239000)`; immutable LOAD is `[0xffffffff80239000,0xffffffff8231b000)`; final RW LOAD ends at `0xffffffff82d8e000`. PT_TLS at `0xffffffff82d55000` has filesz=0, memsz=0x23c (572), align=8. Ordinary BSS starts at `0xffffffff82d56000`, separate from TBSS. This is the actual TBSS-only template, not a claim that every TLS variant was exercised.

The lifecycle fix is present: ordinary `.rodata` has no SHF_WRITE; separate `.init_array`/`.fini_array` retain WA section metadata inside the exactly R, non-executable LOAD. Empty preinit, 64-byte init and 8-byte fini agree with the runtime counts. This renews the actual-image check underlying `audits/2026-10-27-cxx-lifecycle-layout.md`; metadata WA does not make these mapped callbacks writable.

The sole RELA is symbol-zero R_X86_64_IRELATIVE, destination `0xffffffff82d54ec8`, resolver `__mlibc_resolve_strcmp` at `0xffffffff802387f0`. Inspected its entire actual disassembly: CPUID and OSXSAVE-gated XGETBV, bounded image cache writes and RX implementation-address returns; no calls, TLS/FS accesses, stack-canary access or allocation. Cache addresses are in RW. `cxx_guest.rs:146–153` resolves once before TCB construction and callbacks. The prior authentic-image/preflight contract in `cxx_image.rs:66–162,244–270` remains applicable to the matching source. This does not authorize a changed resolver set by numeric RX membership alone.

Decoded the actual eight init pointers in order: `mlibc::init_libc()` (`0xffffffff801e8800`), `init_stdio()` (`0xffffffff802184e0`), then `_GLOBAL__sub_I_` Decoder.cpp (`0xffffffff8011f100`), Encoder.cpp (`0xffffffff80122120`), Format.cpp (`0xffffffff801311e0`), global_config.cpp (`0xffffffff801f2850`), locale.cpp (`0xffffffff801f7ef0`) and time.cpp (`0xffffffff80237c60`). Fini points to `__mlibc_do_destructors()` at `0xffffffff80238a00`. All are genuine RX symbols. `runtime/src/activation.rs:217–227` calls every supplied init entry; `:229–240` executes reverse fini callbacks and completes lifecycle state outside the callback borrow. Actual `aluminos_libc_v1_Fini` disassembly contains the reverse indirect-call loop at `0xffffffff800381b0`, not a no-op replacement. Constructor count is a validated array length, not separate effect telemetry for each callback.

Actual `aluminos_libc_construct_tcb_v1` at `0xffffffff801e8580` initializes the TCB, keys and DTV with SSE/plain stores and direct memset, without requiring preexisting TLS/canary. Publication at `0xffffffff801e84e0` reads FS:0, verifies self/keys/TID/stack/DTV, calls initStackGuard, writes the canary and publishes readiness. This agrees with `personality/libc/sysdeps/aluminos/glue.cpp:85–108` and the accepted TLS owner. `arch/x86_64/context.rs:60–70` saves/restores real FS_BASE and FP controls. `cxx_guest.rs:159–173` assigns scheduler identity, allocates the retained stack and constructs TLS; `:209–212` checks installed FS and successful publication before constructors.

The actual `aluminos_native_entry_v1` at `0xffffffff8010b970` is substantial native code, not a stub/import. Disassembly calls `AK::String::from_utf8` at `0xffffffff801317d0`, `URL::Parser::basic_parse` at `0xffffffff8010de00`, host serialization, string comparisons and default-port logic. It contains field-dependent failure branches, reference-counted destruction, URL::Data destruction and operator delete before returning. These match `personality/libc/native-entry/entry.cpp:8–21`: allocated long input, real parsing, checks of scheme/host/8443/path count/query/fragment, destruction and result 0. This finite parse is distinct from the preceding native HTTPS request; it does not fetch or render the parsed example.com URL.

`cxx_guest.rs:214–217` obtains the actual C return and calls Fini before task Exit. `:225–231` requires idle, joined Exit(0), restored dispatcher FS/FP, and successful TCB/task deregistration. Only then does `:233–235` emit completion. Thus the runtime record is supported by fail-closed execution and join checks, not merely an unconditional success string or linker symbol presence.

## Guest verdict and retained failures

`G/serial.log:66` records authenticated HTTPS for nonce `64e7c555baea1abee6b30d54cbac27f4`; `:67–73` records the corrected startup stages through fini; `:74` is exactly `AluminOS: CXX entry=0 constructors=8 tls=572 thread=2 returned=true`; DISPLAY/PASS follow at `:75–76`. `G/cxx-parser.stdout:1` records strict completion acceptance; matching `scripts/test-cxx.py:12–23` rejects duplicates, FAIL, incomplete/noncanonical records and wrong ordering. No parser relaxation is involved.

`G/result.txt:3–9` records exit Some(0), no timeout, only host-qmp-quit shutdown, checked screenshot, requested/acknowledged quit and Ok(Pass). `G/qmp.jsonl:9–13` independently records screendump acknowledgement and acknowledged quit/shutdown. Both prelaunch and finish clock records end in Ok; finish elapsed time is about 50.21 seconds within the 300-second budget (`clock-finish.txt:5–18`), under the explicitly retained no-host-clock-step premise.

Independently hashed the actual PPM to `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, matching `G/display.sha256`. Viewed the saved PNG and compared its decoded RGB pixels with the PPM: identical. It shows two plain overlapping panels on a dark background. `display-check.txt:1` reports seven exact samples. This is display/scanout evidence, not browser rendering, text/input exercise or C++ UI output.

The original `run.c2NkCCAh/session.log:2815–2818` retains the pre-QEMU writable-section-in-read-only-segment failure. The later corrected aggregate also remains failed: `B/cxx-session.log:1941–1945` records permission denied opening copied `tests/text-guest/target/debug/.cargo-build-lock` and explicitly retains overall failure while collecting guest diagnostics; `:2580` and `R/host-result.txt:1` preserve the failed host command. The task brief records aggregate process exit 1; the host cargo subprocess exited 101. Guest exit 0 does not overwrite either.

The separate `B/host-correction.log:137,197,232` records only the remaining text-guest (1), boot-https (3), https-guest (9) tests passing using fresh target/host-correction output; `:240` records arch-check source-policy pass. The parent reports verified correction process exit 0; this log itself has no explicit shell-exit trailer. No earlier successful host checks were rerun by this review. Snapshot-matching budgets now contain main=32, cxx_guest=27, cxx_image=15 and the cxx-image test registration, resolving the earlier source-review registration gap for this scope. Host correction is separate evidence, not a retroactive aggregate pass.

## Acceptance limits

TLS, initial stack, image, services and runtime intentionally remain resident. The finite thread uses an owned, bounded but unguarded 1 MiB stack (`cxx_guest.rs:134–135,161`); neither stack safety for arbitrary code nor off-stack reclamation is established. Actual Fini and ordinary local C++ destruction executed, but that is not general foreign thread teardown, TLS destructor coverage, unload, crash recovery or repeat initialization. The approved single-CPU/IRQ/foreground and no-unwind contracts remain material. No whole-browser, ARM, general lifecycle or performance acceptance follows. The original full goal stays open.
