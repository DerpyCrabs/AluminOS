# Linking win64_audio_ring

Standalone freestanding metadata module. Rust still owns audio storage, COM references, event handles, format negotiation, resampling, mixing, hardware pacing, guest copies and callback delivery. The kernel has not been wired or booted as part of this change.

## Coordinator steps

1. Add `"win64_audio_ring"` to `DERPL_CRATES` in [kernel/build.rs](../../kernel/build.rs#L274). Its builder already maps targets, sets no-SSE on x86_64, emits bindings and links archives. In [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) include `concat!(env!("OUT_DIR"), "/win64_audio_ring_ffi.rs")` inside a private module and wrap its 20 safe `wa_*` calls. Keep the existing trap and memory routines. Generated Rust checks C layout for Snapshot (48 bytes), Span and Header (24 each).
2. Assign one slot and strictly increasing nonzero u64 epoch per open. Carry the original pair through every worker operation and capture the ticket before dropping the hub lock. Never reuse epochs after process reset. Reject exhaustion. There are 32 independent render slots and 16 waveOut slots with 32 prepared headers each. These fixed limits are implementation choices. Report resource exhaustion at admission.
3. Replace Rust cursor and header bookkeeping with a single authoritative state per object. Keep Rust lifetime pins and serialize multi-call work. The IRQ-masked render registry has rank 2 and the wave registry rank 1. Calls take one lock each, with only descending nesting allowed. Never wait, invoke guest code or touch unpinned memory inside a critical section.
4. Before OS rollout, exercise the integrated revision on Mind and an available Spark with ordinary boot, playback, underrun, reset during playback, close, immediate reopen, host validation and normal shutdown. Check hardware and fallback clock ownership and ordered WOM_DONE before WOM_CLOSE. The standalone proof cannot validate those paths.

## WASAPI and playback

All calls start with `(i: usize, epoch: u64)`. Scalar results and record status fields use zero for success. Check status before using any other field. See [c_abi.derp](c_abi.derp) for the full ABI.

- `wa_open` creates Uninitialized (0). Validate period bounds and prepare pinned storage before `wa_initialize(capacity)` enters Initialized (1). `wa_start` enters Running (2) from Initialized or Stopped (3). `wa_stop` requires Running and a finished reader. `wa_reset` requires Stopped with no outstanding writer. It clears padding and head while retaining monotonic counters and ticket identity. `wa_close` allows non-running clients with no leases, including initialization failure. Closed (4) remains observable via `wa_state` until a higher epoch opens the slot. Apply any required COM idempotence in Rust.
- Use one consistent frame domain per ring. A client-rate ring lets `wa_get_buffer(frames)` reserve exactly the guest request. Preserve contiguous guest staging where required. For each Span use `[offset, offset + first)` then `[0, second)` in pinned storage, checking byte conversion separately. The exclusive linear lease stays in DerpL even for zero frames. Another get returns 0x88890007. Fill both segments as needed, then `wa_release_buffer(ticket, written)` publishes the prefix or cancels with zero. Oversize returns 0x88890009 and retains the lease. A stale ticket cannot release the current buffer. Publication advances the derived tail and padding. It never credits playback.
- `wa_begin_read(demand)` pins up to the available prefix. Keep any tentative resampler state separate until acceptance. `wa_finish_read(ticket, accepted)` takes the serviced demand in ring units, including any silence due to shortage, at most the original demand. Pass zero to abandon a rejected period. Only actual offered audio advances head and frames_played. A shortage increments underruns once. Newly published frames cannot be charged to an earlier short read. Both counters saturate. Use a reset baseline for a reset-relative client clock and account separately for downstream latency. Do not mix client and 48 kHz frame counts. Keep wall-clock pacing disabled while hardware owns progress.
- Stop new work and resolve reader and writer ownership before final COM release. Cancel a writer only after the guest and any copying thread can no longer use it. Free backing storage after closing and fencing outstanding hardware and worker access.

## waveOut

Use `wa_wave_open` and a nonzero per-handle header key. `wa_wave_prepare(key, bytes)` registers a byte limit. Validate guest data, frame alignment and backing capacity before `wa_wave_write(key, bytes)`. Keep a payload or reliable staging record for the whole accepted header. Serialize this transaction with the worker. Merge only mask 0x13 into dwFlags using the returned flags. Prepared is 2, queued 18 and done 3. `wa_wave_query(key)` reads current state.

Call `wa_wave_complete(ticket)` for the oldest queued ticket only after its payload retires. `wa_wave_reset` advances the completion frontier to the last issued ticket atomically, retaining earlier undelivered completions. Fence the old audio and reset timing and conversion state too. For both operations drain `wa_wave_take_done` until a successful zero key. Taking transfers the delivery obligation to Rust. Under the same serialization, retain the pin, update guest flags and enqueue WOM_DONE in order before allowing reuse. Dispatch callbacks unlocked and protect pending deliveries against close and reentrancy. `wa_wave_unprepare(key)`, repeat writes and `wa_wave_close` reject queued or undelivered ownership with 33. Close after draining and fencing callbacks. Errors 5, 7, 11 and 34 denote bad handle, full table or exhausted tickets, bad argument or completion order, and unprepared key.

## Verification

DerpL 0.26.0 proved **159 VCs across 36 functions** for the package. Direct verification of render.derp proved 159 across 27, wave.derp 132 across 21. These overlap. The contracts cover split bounds and conservation, exclusion of unread data from write spans, cursor bounds, publication, consumption, saturating clocks, transition guards, header flags and ordered completion frontiers. Linear checking enforces lease consumption. The proof does not cover every callback interleaving, foreign buffer lifetime or device behavior.

All 10 tests passed with sanitizers and under Miri seeds 1, 7 and 42. Five negative cases produced their specified diagnostics. A linked host Rust program checked all exports and 32,768 ring steps against an independent model. The freestanding bindings compiled under no_std with warnings denied. Both archives expose 20 wa_ symbols. Production trust sites total zero.

| Target | Archive bytes | Text | Data | BSS | Largest static frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 no-SSE | 21894 | 12415 | 0 | 15760 | 168 |
| aarch64 | 21750 | 11483 | 0 | 15760 | 176 |

Frames exclude callees. The x86_64 disassembly contained no XMM, YMM or ZMM registers. Reproduce from this directory. Generated output stays under ignored `target/derpl-verify/win64_audio_ring/`.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
export T="$(realpath -m ../../target/derpl-verify/win64_audio_ring)"
mkdir -p "$T/x86_64" "$T/aarch64"
export TMPDIR="$T"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$T"
for src in . render.derp wave.derp; do
    derp verify "$src" --freestanding --no-alloc --target-dir "$T"
done
derp test . --sanitize --target-dir "$T" -o "$T/suite"
for seed in 1 7 42; do derp miri --test . --schedule-seed "$seed" --target-dir "$T"; done
for f in compile_fail/*.derp; do
    log="$T/${f##*/}.log"
    if derp check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    grep -q "$(grep -o 'DL[0-9]*' "$f")" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/libwin64_audio_ring.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/libwin64_audio_ring.a"
for lib in "$T"/*/*.a; do llvm-size "$lib"; llvm-readelf --stack-sizes "$lib" | sort -nr | head -6; done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
rustc --edition 2024 --crate-type rlib -D warnings --crate-name win64_audio_ring_ffi --out-dir "$T" - <<RUST
#![no_std]
pub mod win64_audio_ring { include!("$T/ffi.rs"); }
RUST
derp build . --lib --release --target-dir "$T" -o "$T/libwa_host.a"
# Optional local evidence replay when the archived host harness is present
if test -f "$T/host.sh"; then bash "$T/host.sh"; fi
```

## DerpL issues

- A module constant directly in `decreases(LIMIT - i)` triggered DL2002. The checker accepts an unsigned local bound with an invariant equating it to LIMIT.
- The linear mutex requires a disposer even for the permanent registry. A panic-only disposer fails direct module verification with DL5001. The implemented disposer moves through the fixed slots and consumes each held lease explicitly. It is never a runtime close path.
- Package and direct module verification select different function sets. Direct checks above include implementation bodies beyond the package entry. No solver timeout, trust escape, compiler change or standard library patch was needed.
