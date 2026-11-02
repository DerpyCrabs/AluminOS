# Bootstrap and owned-growth heap focused checks

Run only on Spark 2/3, with at most eight jobs. For standalone host checks, copy
`kernel/src/heap.rs` and `tests/heap/` into an isolated directory:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
rustc --edition 2024 --test tests/heap/tests.rs -o heap-tests
./heap-tests --test-threads=8
```

Ten tests exercise the production allocator logic. Each test uses its own static
bootstrap arena; dynamic backing is a permanently retained, page-aligned host
allocation. This substitutes only for the unsafe backing premise. No test creates
fake physical ownership or runs the trusted Frames adapter with invented inputs.
Tests cover allocation/free/alignment/nonoverlap, coalescence, exhaustion, multiple
regions, measured font-sized allocations, rejected bounds/publication, zeroed and
successful/failed realloc, and unwind recovery. Host metadata uses the process
allocator; production bookkeeping consumes global-heap bytes permanently.

For the **actual x86 freestanding link fixture**, copy the checkout (excluding
`.git` and `target`) to a Spark directory named `/tmp/aluminos-heap.XXXXXXXX`.
The fixture modifies main only in that disposable copy, adding the proposed parent
hook to real static Frames. It does not replace ownership APIs or use test stubs:

```sh
python3 tests/heap/link-fixture.py "$PWD"
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=8
cargo build -j 8 --release -p aluminos-kernel \
  --target x86_64-unknown-none -Zbuild-std=core,alloc -Zbuild-std-features=
file target/x86_64-unknown-none/release/aluminos-kernel
readelf -h target/x86_64-unknown-none/release/aluminos-kernel
```

If parent integration has already installed the hook, inspect it and omit the
fixture patch script. The historical `freestanding.rs` is a module-only wrapper;
compiling it as an rlib is not actual kernel link evidence. This tranche uses the
actual x86 link above. Guest integration and low-VA libc/GC mapping are separate.
See ADR0045 for contracts, exact unsafe ceilings, and recorded red/green results.

## Font parsing scan regression (native Spark host only)

`scan-fixture.py ROOT OUTPUT [--plain]` copies the actual allocator and instruments
bitmap search reads and candidate iterations with allocation-free thread-local
counters. Production has no counters or new unsafe blocks. The fixture is a
standalone Cargo workspace and does not inherit kernel target flags. It uses the
same Fontdue version/features and trusted embedded font as `ui/font`; font source
bytes and growth metadata stay on the system allocator, while all font parsing
allocations use the actual 8 + 32 MiB heap. This is a host benchmark, not a guest
ownership or timing proof. `--plain` removes counters for a timing cross-check.

In an isolated Spark 2/3 directory containing the files above and
`resources/fonts/DejaVuSans.ttf`:

```sh
python3 tests/heap/scan-fixture.py "$PWD" "$PWD/scan"
rustc --edition 2024 --test scan/heap.rs -o scan/tests
./scan/tests --nocapture
cargo run --offline --release -j 8 --manifest-path scan/Cargo.toml -- \
  resources/fonts/DejaVuSans.ttf
```

Three additional checks cover occupied-prefix and free-run word bounds, exact
first-fit offsets/bitmap equality over 120,000 deterministic allocation/free
steps, exhaustion/fragmentation/alignment/partial final words, and neighboring-bit
preservation for partial/full-word marks. The two work bounds fail on the original
allocator (524,225 / 524,288 reads; bound 8,194). They are independent of wall time.
The ten public allocator tests remain the production API/growth/realloc checks.

Evidence is in `evidence/scan/`. `allocator-change.patch` isolates this task from
pre-existing heap-growth edits. Fontdue iterates a hash set of glyph indices;
separate processes need not have identical allocation-order hashes. The benchmark
hash is diagnostic, not an equivalence assertion; the deterministic first-fit
oracle checks exact offset and bitmap equivalence after every operation.

## Preemption exclusion regression

The allocator masks local interrupts before taking its metadata lock, then
unlocks before restoring the previous mask. Callers need no separate mask for
implicit allocation/destruction. IRQ/fault handlers still must not allocate.

`preemption.py` substitutes only privileged interrupt masking with a host model
and injects a pending allocator user at restoration. It checks masked lock entry,
nested state preservation, unlock-before-reschedule and unwind cleanup. Run on
an assigned remote host; generated files belong under ignored `target/`:

```sh
python3 tests/heap/preemption.py target/heap-preemption
rustc --edition 2024 --test target/heap-preemption/tests.rs -o target/heap-preemption/tests
target/heap-preemption/tests
```

Generating a separate fixture with `--unmasked` must fail on enabled-interrupt
lock entry. This deterministic negative control complements the real desktop
stress run; it does not emulate hardware IRQ delivery.
