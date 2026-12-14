# Win64 jobs and commit bridge

The package is standalone. The coordinator owns kernel wiring. [c_abi.derp](c_abi.derp) defines the 20 C exports. [tests.derp](tests.derp) exercises them. [AUDIT.md](AUDIT.md) describes the current Rust behavior.

## Coordinator wiring

1. Add `"win64_jobs"` beside `"win64_pipes"` in [DERPL_CRATES](../../kernel/build.rs#L275). The shared build helper already selects the target, disables SSE on x86_64 and emits the Rust module. In [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L27) include `concat!(env!("OUT_DIR"), "/win64_jobs_ffi.rs")` in a private module. Keep typed wrappers. External archive dependencies are derp_trap and, on aarch64, memcpy and memset.
2. Replace JOBS, ACCOUNTS and LIMITED in [win64_jobs.rs](../../kernel/src/win64_jobs.rs) together. Keep guest parsing, access checks, live PID resolution, backing allocations, port references and wakes in Rust. Serialize job calls with process creation, termination, duplication and retirement. The registry takes IRQ lock level 2 and its linear lease table takes level 1. No callbacks occur inside either lock. Release locks before guest access, allocation, signalling or waiting.
3. At session setup call `wj_reset()` only at quiescence. Register the primary with `wj_start(0, primary, 0, &mut empty_list)`. At [child admission](../../kernel/src/win64_runtime.rs#L5594) copy up to 64 validated startup handles into a zero-filled JobList and call `wj_start(parent, child, count, &mut list)` before any charges. Register even children with no jobs. An explicit list may overlap inherited jobs, but two aliases of one job in the explicit list fail. An unregistered nonzero parent contributes no memberships. The adapter must validate parent liveness. Retire a failed launch through the existing PendingChild cleanup.
4. Route creation, assignment, membership, association, query, termination and close directly to the corresponding `wj_*` calls. `wj_assign` also admits an externally validated, previously untracked PID to an unrestricted-memory job. `wj_contains` with handle zero queries any membership. Keep the existing handle range [0x35000004, 0x36000000) and stride 4. In [DuplicateHandle](../../kernel/src/win64_runtime.rs#L10909) resolve source and destination process access first. `wj_duplicate(src_pid, handle, dst_pid, &mut out)` creates an independent alias. Enforce access masks, inheritance policy and CLOSE_SOURCE in the adapter. Never expose a raw object index.
5. Pass normalized class 2 or 9 fields via Limits. Flags are active count 0x8, process bytes 0x100, job bytes 0x200, die-on-exception 0x400 and kill-on-close 0x2000. The exception flag is stored for round-tripping. The runtime still owns exception handling. Check `Info.error` before using query data. Class 9 is 144 bytes. Write flags at +16, active limit at +40 and four u64 values at +112, +120, +128, +136 for process_limit, job_limit, process_peak and peak. Job limits use zero for disabled. `wj_process` reports the effective process ceiling (u64::MAX if unlimited), used and peak. Nesting follows the Rust membership set, with every member charged to every enclosing job. No breakaway policy or explicit job tree is added.
6. On [worker exit](../../kernel/src/win64_runtime.rs#L3205) call `wj_release_thread(pid, tid)` with the full u64 TID. Call `wj_retire_process(pid)` at last-thread or zero-worker cleanup, including failed launches. It consumes pending and published blocks, removes memberships, emits final notices and closes all owned aliases. Do not reuse a PID until its callbacks have finished. Reset consumes remaining leases and discards queued effects without rewinding either serial.

## Charges and effects

For each positive byte delta call `wj_reserve(pid, kind, key, bytes, &mut ticket)`. Use a unique live key within each (pid, kind). Reserve before an external operation, then call `wj_publish(pid, ticket)` exactly once on success. A scoped guard calls `wj_rollback(pid, ticket)` on failure. The reservation counts toward used and peak immediately. A quota denial changes neither. Only an unpublished ticket can roll back. After successful release of backing call `wj_release(pid, kind, key, 0)` for the whole block. A positive final argument releases part of kind 5 only.

| Kind | Identity and adapter responsibility |
|---|---|
| 1 thread | Full TID, worker stack reservation at [spawn](../../kernel/src/win64_runtime.rs#L3772). |
| 2 view | Private mapping ID, page-rounded bytes, remove on [unmap](../../kernel/src/win64_runtime.rs#L16103). |
| 3 image | Unique loader ID for each image, including DLLs. Published images persist to retirement. |
| 4 heap | Allocation ID mapped to the returned address. Preserve old storage until realloc succeeds. |
| 5 private | One ID per newly committed interval delta. Retain the Rust range map for overlap and split bookkeeping. Charge zero for reservation alone or recommit. Refund only successfully decommitted portions against their original IDs. |

Use adapter-generated IDs for unknown future addresses and keep their mapping until successful free. Preallocate the mapping metadata. The module has 64 objects, 512 aliases, 513 process records, 4,096 live blocks and 1,024 FIFO entries. Review block capacity against actual guest heap demand before deployment. Validation errors are 5 for denied or duplicate, 6 for invalid handle, PID or ticket, 8 for capacity or quota, 50 for unsupported configuration and 87 for bad arguments. Zero means success for status returns. All inout arguments require initialized, exclusive kernel locals. Use output values only after success.

Drain both queues after mutations, including a failed reservation. On 170 drain and retry the unchanged operation. Admission, association replay, memory violation and retirement preflight their entire notice batches. A pending stop also blocks retirement until popped.

* `wj_pop_notice()` returns zero code when empty. Codes are 6 NEW_PROCESS, 7 EXIT_PROCESS, 4 ACTIVE_PROCESS_ZERO (PID 0), 9 PROCESS_MEMORY_LIMIT and 10 JOB_MEMORY_LIMIT. For simultaneous breaches each bound port gets its applicable codes in job-slot order, process before job. Association replays existing members in process-slot order, which can differ from Rust PID order. Post (port, code, key, PID, 0) in FIFO order. Pin port identities and reserve downstream capacity or retain a popped packet for retry. The current lossy enqueue helper cannot guarantee delivery.
* `wj_pop_kill_pid(&mut code)` returns the lowest pending PID or zero. Overlapping stops coalesce, preserving the first code. Last kill-on-close uses 1. Explicit termination selects current members and leaves the object reusable. Selected processes cannot admit children or new charges. Keep a popped action until accepted by the process engine. Route the primary to runtime shutdown, defer event wakes and drain again after owner retirement.

## Verification

Run from the repository root with DerpL 0.26.0. All products belong in the ignored verification directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/target/derpl-verify/win64_jobs"
mkdir -p "$V/x86_64" "$V/aarch64"
cd derpl/win64_jobs
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
for part in accounting leases notices; do
    derp verify "$part.derp" --freestanding --no-alloc --target-dir "$V"
done
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_rollback.derp) code=DL3102 ;;
        *) code=DL3101 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libwin64_jobs.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libwin64_jobs.a"
for f in "$V"/*/libwin64_jobs.a; do
    size "$f"
    llvm-readelf --stack-sizes "$f" | sort -rn | head -1
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '#![no_std]\npub mod jobs { include!("%s/ffi.rs"); }\n' "$V" | rustc --edition 2024 --crate-type rlib -D warnings --crate-name win64_jobs_ffi - --out-dir "$V"
```

Package verification proved **273 VCs across 64 functions**. Individual checks proved 109 across 8 for accounting, 148 across 26 for leases and 120 across 12 for notices. These totals overlap. Z3 proves the stated transition contracts including `new_total - new_member == old_total - old_member`, usage bounds, peak monotonicity, failed charge identity and refund arithmetic. Linear moves and lock levels are compiler checks. Whole-table correspondence across arbitrary call sequences, external liveness, backing operations and actual IOCP delivery remain outside the proofs.

All 12 tests passed under sanitizers and each Miri seed. Five negative fixtures failed with their intended diagnostics. The generated Rust module compiled under no_std with warnings denied. A host-linked Rust smoke test exercised all four record layouts and the charge, notification and kill paths. After kernel integration, verify guest startup, memory denial, duplicate close, IOCP delivery and normal shutdown on Mind and an available Spark from the same revision.

| Target | Archive bytes | text | data | bss | Largest individual frame |
|---|---:|---:|---:|---:|---:|
| x86_64 no SSE | 27,864 | 15,266 | 0 | 262,752 | 168 |
| aarch64 | 28,360 | 14,716 | 0 | 262,752 | 176 |

## DerpL issues

* On the x86_64 release build, destructuring a 4,096-entry linear array with separate held and published variants in `Table.dispose` produced DL5004, a 163,848-byte frame. A single occupied variant with a private publication bit and an `if let` consumer keeps the static destructor small. Both builds retain the 4,096-byte annotation.
* Z3 timed out on the combined limit and peak postcondition in `replace_member` with just a subtraction-based capacity premise. Stating the equivalent addition bound explicitly resolved it. The caller proves both from `fits`. No trust or disabled verification was needed.
* The verifier checked the mutex closure separately from the outer owner guard. The nonzero owner check for `open` is inside the closure. No SDK or standard library edits were required.
