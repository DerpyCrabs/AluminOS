# Browser prerequisites: independent finite review — 2026-10-27

Verdict: **A — close the initial configure_browser/GetCwd P2 for the exact frozen source plus the narrow delta. B — accept the retained positive x86 owned-VM/Cxx guest execution.** No consequential blocker found within these two scopes. They are separate source/host-regression and guest-runtime acceptances, not full browser acceptance or approval of the concurrently changing checkout.

Only this review file was written. No builds, tests, VM/ARM runs, agents or source edits were performed. Evidence inspection and hashing were read-only, including the retained Spark2 checkout. Existing audit conclusions are carried forward only within their stated contracts.

## A. Frozen 82-export capabilities plus CWD correction

Independently rehashed `personality/libc/runtime/evidence/capabilities-frozen-0068/sources-and-evidence.tar.gz`: `ae2e8901be96b63843e5c3fc4319e8a9830bd082f78fb2606409b6c622ff64d7`. Every entry in adjacent `files.sha256` matches its archive member. The original freeze remains intact. This review compares the correction directly against archived source, excluding concurrent backend/VM changes.

The two corrected files match the requested and retained `cwd-fix-0068/tested.sha256` identities:

- `personality/libc/runtime/src/browser.rs`: `98883fe8f09e3e65bcb0122c3dd22845d91fee53efada1f97b1e1a635644e019`.
- `tests/personality-backend/browser_calls.rs`: `e11a05e4051dd1b22d8eea0d56052e9f77c20d040eaf88649ce78d2247dada4d`.
- The regression's backend remains the frozen `1ef4f8804d5af50a6a0db642400cce8979bce248f99dfb79f30f8acdb4315bdb`; no acceptance of today's backend follows.

`configure_browser` now follows the closest working example, Chdir: open the owned directory, require directory kind and search permission, obtain its canonical `file_path` into staging storage, validate its nonempty bounded absolute NUL-free spelling, then publish cwd capability/path/length and BrowserConfig. All fallible operations precede publication. Failure drops the temporary capability while retaining prior configuration; no new scheduling or foreign callback is introduced. The production frozen backend supplies canonical owned paths. This closes the identified successful-configuration inconsistency.

The regression changes the initial cwd from `/` to `/res/fonts/..` and calls the actual GetCwd export immediately after configuration, requiring `/res` before existing Chdir coverage. Retained `red.log` shows the exact original spelling assertion failure; `commands.json` records exit 101. `green.log` records one passing test, twelve filtered; commands records exit 0. This is a focused retained host regression, not a fresh broad run or new x86 execution claim. Failure-staging correctness is source-reviewed, not claimed as newly executed negative coverage.

The recovered historical `provenance/acpi_host.rs.txt` independently hashes to `3cd9b28a2762153e34b5142e5267dd2b4becde40836f35293fd421ccbbc244d3`, closing the specific missing-file identity gap in the earlier audit. Its exclusive state admission, real interrupt-mask token stack and allocation/free masking are consistent with the frozen backend's sole-CPU foreground contract. This is historical dependency evidence, not a review of current Host behavior or the later VM hooks. No whole-Host re-audit is claimed.

Archived `resource-api.txt` explicitly labels `10507b22d720f40d466bb66ea8ba1756dd06d0c5bf1be3c2424f117375e0790f` as `backend_sha256`; ADR0068 now accurately distinguishes it from an undefined-symbol-list hash. The original eight-pending closure record is not retroactively assigned a different source identity.

Acceptance retains the earlier audit's 82-export/38-error-only, finite filesystem and scheduler contracts and limits. Before successful browser configuration or Chdir, GetCwd can still return Config.cwd's startup spelling; canonical capability-backed output is accepted only after that setup. No complete browser link, LibJS/Web execution, new VM/thread/Exit support, or general POSIX conformance follows.

## B. Actual owned-VM positive x86 guest

Inspected local invocation `target/owned-vm-integration/logs/run-1793052156787533502-4045374` and retained `spark-2:/home/crab/Projects/AluminOS-runs/owned-vm-guest.P0BpY4a2`. Guest directory: `x86_64-cxx-1793052411214512706-4095235`.

The local and remote actual `cxx-kernel.elf` independently hash to `046db72bbe0f69b1d45c05add81b6cad496f792ef882c8dfbc18944e60ba222c`, matching guest `image.sha256`. Read-only hashing of all 3,002 manifest-listed remote source files found no mismatches. The mapping owner, boot Store, table planner, Cxx guest, Host and parser identities match the six pins in `audits/2026-10-27-owned-vm-integration-source.md`. Thus that source review is connected to this changed guest image, rather than to the earlier compile probe or old Cxx binary. The saved disassembly also matches `ce6b5cce6c82051f1a41a76834355f1493aa77b135adc605a9a48abcac195342`.

Retained production build output records successful linking and page-aligned image/full LOAD coverage verification. The focused retained driver verifies the invocation source manifest and calls production `boot()` on the existing image. The original `driver-compile-failure.log` remains: duplicate `run`, consequent argument mismatch, and integer-versus-Duration timeout errors. The corrected wrapper is retained under `target/retained_boot.rs`; these were host-driver compilation failures, not guest failures and not erased aggregate failures.

Serial records show exactly the required progression:

1. HTTPS verified for aluminos.test/aluminos with nonce `dd5ee4f9480972ac51f0473297f7b9c7`.
2. `OWNED-VM mapped=2 protected=ro-rw unmapped=2 reclaimed=2 reused=2`.
3. Actual native relocation/TLS/dispatch/constructor/entry/fini stages, then `CXX entry=0 constructors=8 tls=572 thread=2 returned=true`.
4. DISPLAY ready at 1024×768, followed by TEST PASS.

The matching source emits the VM marker only after initialized payload read/write, RO read, RW restoration, unmap returning original Pages/content, and exact physical reuse with allocator-zeroed contents. It then supplies a separate retained 256-page (1 MiB) guarded owned stack to the scheduler/TLS path. This establishes the finite positive integration, including actual Cxx return, rather than merely recognizing an arbitrary marker.

`result.txt` records `Ok(Pass)`, exit `Some(0)`, no timeout, checked screenshot and acknowledged quit. `qmp.jsonl` independently records screendump acknowledgement, host quit, host-qmp-quit SHUTDOWN and quit acknowledgement. `host-result.txt` is `Ok(())`. The parser's retained output verifies native completion; its source requires the single exact VM marker between HTTPS and Cxx. The saved parser RED rejects the old log without that marker. Display evidence records seven exact RGB samples; the parent's inspection of the actual PPM is acknowledged, not represented as a new visual inspection by this reviewer. It depicts the existing panels, not browser content.

The bootstrap request in the retained source is 1 MiB. The prior linked-chain accounting of approximately 574 KiB applies to the hash-matched disassembly, leaving approximately 450 KiB for that specified normal path. This is neither a runtime high-water measurement nor a universal stack bound. A 512 KiB total bootstrap budget remains unacceptable for this chain.

The source-policy condition is closed narrowly: the retained derivative registers exactly memory=16, runtime=19, mapping_owner=8, boot_store=12, removal tests=4 and cxx_guest=29, retaining manifest/tables=0 and Host=37. The immutable build snapshot still has the earlier policy hash `401bd4485bce60be14c14383abc96103f3f84ac6e5b81510eb24ff320919871c`; the corrected derivative policy is `eaa8da726bc2980b4e4b3a5f763dae5ca4a005e9e51eacbc75e369e20142b0a7`. Their diff is exactly those approved registrations. Among manifest-listed derivative files, only the accumulating compile log and policy differ from the snapshot. `policy-driver-registration-failure.log` preserves rejection of the temporary unregistered driver; after moving it under target, `policy.log` records source-policy PASS. This does not certify the shared main checkout or claim the original build snapshot already passed policy.

Retained focused memory evidence remains separate: 23 tests in focused-green and two final removal tests. No new aggregate broad-suite success is inferred from this guest, and prior aggregate failures remain unchanged.

## Finite acceptance boundary

The pending positive runtime acceptance in `audits/owned-vm/guest-evidence.md` can close for this exact ELF/source/evidence set. The earlier VM source review's ownership, sole-CPU foreground, no-unwind and no-concurrent-foreign-access contracts remain in force. No hardware guard-fault, RO-write-fault, NX-execution-fault or stale-unmapped-VA fault probes were run; none are accepted here. Failure quarantine remains source-reviewed, not guest-injected. No physical RO isolation from the HHDM, VA/table reclamation, SMP, ARM, full browser execution or whole-tree acceptance follows. These unclaimed capabilities are outside this finite positive acceptance, not newly introduced blockers.
