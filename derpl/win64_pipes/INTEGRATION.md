# Win64 process and pipe bridge

The package is standalone. The coordinator owns all kernel changes. [c_abi.derp](c_abi.derp) is the export list. Generate the header and Rust module from the same package as the archive. Temporary verification files live under `target/derpl-verify/win64_pipes/`.

## Build and verification

Run from the repository root with DerpL 0.26.0.

```bash
set -eu
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
export PATH=/home/crab/Projects/DerpL/bin:$PATH
T="$PWD/target/derpl-verify/win64_pipes"
mkdir -p "$T/x86_64" "$T/aarch64"
cd derpl/win64_pipes
derp fmt --check .
derp fmt --check compile_fail/*.derp
derp check . --target-dir "$T"
derp verify . --target-dir "$T"
for part in bounds handles framing lifecycle pipes; do
    derp verify "$part.derp" --target-dir "$T" --freestanding --no-alloc
done
derp test . --sanitize --target-dir "$T" -o "$T/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$T"
done
for f in compile_fail/*.derp; do
    log="$T/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_move.derp) code=DL3102 ;;
        *) code=DL3101 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/libwin64_pipes.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/libwin64_pipes.a"
for lib in "$T"/*/libwin64_pipes.a; do
    size "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
done
derp emit-h . --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.h"
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod pipes { include!("ffi.rs"); }' > "$T/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$T/check.rs" --out-dir "$T"
```

Package verification proved 134 VCs over 48 functions. Separate checks proved 75 for bounds, 87 for handles, 115 for framing, 169 for lifecycle and 198 for pipes. These counts overlap. They cover generated obligations for the stated contracts. Indirect calls, external effects and whole-program liveness remain outside those proofs. All 14 tests passed with sanitizers and on each Miri seed. Five compile failures matched their intended diagnostics. The generated Rust module compiled with warnings denied and a host-linked Rust smoke test exercised all seven record layouts.

| Freestanding target | text | data | bss | Largest individual frame |
|---|---:|---:|---:|---:|
| x86_64, no SSE | 25,251 | 0 | 462,920 | 568 |
| aarch64 | 23,208 | 0 | 462,920 | 464 |

Sizes are bytes. Frames exclude nested callers and Rust. The two single-method `impl` blocks carry the stack attribute immediately before the block, where this SDK applies it to the first method. The lock order is family at level 2, then either process leases or pipe registry at level 1. Both terminal locks execute independently. No callbacks into Rust, allocation or blocking occur under these locks.

## C ABI

C23 with natural alignment and standard fixed-width types. These aliases abbreviate the generated declarations. All records pass by value. Output arguments are synchronous exclusive borrows of initialized kernel locals. No output pointer may be null or refer directly to guest memory. Scalar status returns use Win32 codes with zero for success. Check status before using an output.

```c
#include <stdint.h>
#include <stdbool.h>
typedef uint32_t U;
typedef uint64_t H;
typedef struct { U pid, access, error; } Target;
typedef struct { U pid, error; H event; bool primary, last; } Exit;
typedef struct { U pid; H name; U access, mode, flags, limit, outgoing, incoming; } Create;
typedef struct { U pid; H tid, handle, over; U op, length; H event; } Request;
typedef struct { U error; H instance; U state, server, client, queued, first_message, mode, flags, modes; bool is_server; } Info;
typedef struct { U error, offset, bytes; } Step;
typedef struct { H ticket; U bytes, error; H event; bool post_port; } Completion;

U wpipe_init_primary(U pid, H event);
U wpipe_register_child(U owner, U pid, H event, H *out);
U wpipe_reap_child(U pid);
U wpipe_open_process(U owner, U pid, U rights, H *out);
U wpipe_duplicate_process_handle(U owner, H src, H h, H dst, U rights, U options, H *out);
Target wpipe_process_target(U owner, H h, U access);
bool wpipe_close_process_handle(U owner, H h);
U wpipe_get_exit_code(U owner, H h, U *code);
H wpipe_process_wait_event(U owner, H h);
U wpipe_register_thread(U pid, H tid);
bool wpipe_thread_cancelled(H tid);
H wpipe_next_cancelled(U pid, H after);
Exit wpipe_mark_child_exited(U pid, U code);
Exit wpipe_terminate_process_handle(U owner, H h, U code);
Exit wpipe_retire_thread(H tid);
Exit wpipe_retire_pipe_io(H tid);

U wpipe_create_pipe(Create c, H *out);
U wpipe_open_client(U pid, H name, U access, U flags, H *out);
U wpipe_duplicate_pipe(U src, H h, U dst, U rights, bool inherit, U options, bool inherited, H *out);
U wpipe_submit_io(Request req, H *ticket);
U wpipe_disconnect_pipe(U pid, H h);
Info wpipe_pipe_info(U pid, H h);
U wpipe_configure_pipe(U pid, H h, U modes, U mask, U flags, U mode);
U wpipe_close_pipe(U pid, H h);
U wpipe_cancel_io(U pid, H h, H over, H tid);
Step wpipe_progress(H ticket, bool immediate);
Completion wpipe_io_status(U pid, H h, H over);
Completion wpipe_claim(H ticket);
bool wpipe_ack(H ticket);
U wpipe_notification_modes(U pid, H h, U modes);
Step wpipe_sync_step(U pid, H h, U op, U length, bool waiting);
```

## Coordinator wiring

1. In [kernel/build.rs](../../kernel/build.rs#L279) add `build_derpl_crate(&derp, root, &out_dir, derp_target, no_sse, "win64_pipes")` beside the other modules. In [kernel/src/derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) include `concat!(env!("OUT_DIR"), "/win64_pipes_ffi.rs")` inside a private module. Expose typed safe calls. Reuse the kernel's existing `derp_trap`, memcpy and memset. The generated Rust exports use safe externs for values and safe wrappers for exclusive borrows.
2. In [win64_multiprocess.rs](../../kernel/src/win64_multiprocess.rs#L80) retain Rust strings, tokens, DPI state, mappings, job records and event references. Use DerpL as the single owner of process handles, pending operations, thread cancellation and connection state. Keep a Rust adapter lock around mutations that also affect Rust resources, including handle resolution for pipe duplication. Never sleep, invoke guest code, signal events or join a worker under this lock. Pin event objects across deferred wakes. Reserve all fallible storage before committing a core transition.
3. At [primary setup](../../kernel/src/win64_runtime.rs#L5882) initialize with a nonzero PID and explicitly register its main TID. Register every subsequent worker before it can enter Win64. Pass the full [TEB TID](../../kernel/src/win64_runtime.rs#L3018), including for cancellation and retirement. Register children before inheritance. Handle serialization starts at 0x52000000 for processes and 0x51100000 for pipes and advances by four without wrapping or rewinding on reset. A full table or exhausted range returns 8. The limits are 512 children plus primary, 1,024 process leases, 1,024 threads, 512 instances, 2,048 pipe leases and 512 outstanding tickets.
4. Resolve process access with the actual caller PID. The pseudo-handle is UINT64_MAX. Rights are masked to 0x1fffff and query information implies limited query. Duplication resolves both process handles with 0x40. Options 1 and 2 mean CLOSE_SOURCE and SAME_ACCESS. For pipe duplication the ABI takes already authorized PIDs. Resolve them under the same adapter lock, using zero for an invalid destination so CLOSE_SOURCE still executes. Normalize file rights using [file_rights](../../personality/win64/src/pipe_io.rs#L213). Pass `inherited=true` only for selected inheritable parent handles during child creation. On failure abort the unpublished child and retire all its aliases before releasing the adapter lock.
5. On exit call mark or terminate once. Check `Exit.error` first. `primary` hands shutdown to the runtime. Enumerate cancelled workers with `next_cancelled(pid, after)` starting at zero until it returns zero. Wake them outside locks. Only `last=true` triggers child cleanup and signalling the nonzero exit event, including zero-worker exits. External handles keep the child's code queryable. Reap only after closing the final reference and releasing child resources. At quiescent session teardown use `init_primary(0, 0)` before discarding sidecars. Retry 170 after existing claims finish.

## Transfer and publication protocol

* Intern normalized names to unique nonzero IDs. Hold name references through the final instance close. Preallocate two Rust byte FIFOs per instance with the exact capacities supplied in Create. `Info.instance` is a reusable one-based storage index, never a durable handle. Track alias membership in the adapter for event associations and close cleanup. States 1 through 4 mean listening, connected, broken and detached. Clear the Rust FIFOs on explicit disconnect, relisten and slot reuse. Preserve unread bytes on ordinary peer close. A read after draining returns 109. For WaitNamedPipe scan the tracked live servers for a matching listening name and retain the runtime shutdown and timeout checks.
* Mode bits 1, 2 and 4 select NOWAIT, message reads and message type. Configure takes sticky notification modes 0..3, a two-bit handle flag mask and values, and either UINT32_MAX to leave read/wait mode unchanged or a replacement 0..3. Notification bit 1 suppresses an immediate success packet. Bit 2 concerns the file object's event, separate from the explicit OVERLAPPED event. An odd explicit event suppresses port posting. Each message channel tracks 32 frame lengths. A full ring applies backpressure. A message larger than its FIFO returns 87. Zero-length transfers complete without adding a frame.
* For [WriteFile](../../kernel/src/win64_runtime.rs#L9137) and [ReadFile](../../kernel/src/win64_runtime.rs#L11348) keep the runtime size cap. Snapshot writes and reserve read staging, completion port capacity and event references first. Pin the OVERLAPPED and read destination for their allocation lifetime. Reject ranges whose owner cannot be pinned, including foreign worker stacks. Use op 1 for connect, 2 for read and 3 for write. Submit with the real handle, PID, full TID, event and numeric OVERLAPPED identity. A successful submit reserves the identity and returns a unique ticket. Install its sidecar, reset the validated event and publish pending status before releasing the adapter gate. A rejected submit must leave the guest record untouched.
* Drive progress under the adapter gate in ticket order until no bytes move or operations finish. Use `immediate=true` only for the current submit before returning to the caller. A Step commits metadata. Append exactly the indicated snapshot prefix at `offset` or pop exactly `bytes` into private staging before another operation can touch that FIFO. Error 997 can include a partial write. Error 234 includes a valid read prefix. Error 1168 means the ticket is no longer waiting. Use sync_step for synchronous calls under the same gate, including zero-length calls. Pass waiting only after a connect poll. Sleep outside locks on 997 and preserve the original shutdown and epoch logic. Pump after connect, disconnect, transfer, cancel, close and retirement. CancelIo supplies the caller TID. CancelIoEx supplies zero. Zero over matches all requests on the lease.
* Claim a specific ticket or use zero to drain ready results. Zero returned ticket means no action. A nonzero claim is exclusive and holds retirement until ack. The Rust publisher must finish on every path. Use a scoped guard and only pre-reserved operations. Copy staged data to the pinned destination, write byte count then NT status, and queue any associated packet exactly once according to `post_port`. Map Win32 234 to STATUS_BUFFER_OVERFLOW and retain its byte count. Acknowledge only after the final guest access, then discard the sidecar and deliver deferred wakes outside locks. Do not call the old [Completion::finish](../../kernel/src/win64_overlapped.rs#L73) as a second publisher.
* Route [GetOverlappedResultEx](../../kernel/src/win64_extended.rs#L1357) through io_status with owner, handle and address. The result stays incomplete until ack. The core retains the latest 512 acknowledgements and invalidates matching identities on reuse and retirement. Preserve older published results in the Rust adapter if needed for later queries. A miss returns 1168. Never fall back to an unchecked address read.
* At [worker exit](../../kernel/src/win64_runtime.rs#L3205) call retire_pipe_io before freeing any stack storage. This closes admission, consumes unclaimed tickets and does no guest write. Error 170 requires releasing the gate, letting existing publishers acknowledge, then retrying before freeing memory. After success discard that worker's remaining sidecars without signalling or writing. At [last-thread cleanup](../../kernel/src/win64_runtime.rs#L3222) call retire_thread. It includes the same fence if the earlier stage was skipped. Release process sidecars and associations on final exit. Never use a stale ticket as an address.

The host and cross-compile checks exercise the core and its ABI. After Rust integration, validate actual guest byte copies, event/IOCP ordering, shutdown and Steam on the normal Mind and Spark workflow. Those checks require the separate kernel changes.
