# Bootstrap heap focused checks

Run only on Spark2/3, in an isolated temporary directory containing
`kernel/src/heap.rs` and `tests/heap/`. No Cargo workspace or dependencies needed:

```sh
rustc --edition 2024 --test tests/heap/tests.rs -o heap-tests
./heap-tests
rustc --edition 2024 --crate-type rlib --target aarch64-unknown-none tests/heap/freestanding.rs -o heap-aarch64.rlib
rustc --edition 2024 --crate-type rlib --target x86_64-unknown-none tests/heap/freestanding.rs -o heap-x86_64.rlib
```

Each host test has a separate permanently mapped static arena. Host address
coverage substitutes only for the unsafe initialization premise; these tests do
not validate kernel page-table takeover, IRQ/SMP execution, or filesystem guests.
The standalone freestanding wrapper checks the production heap module and
`#[global_allocator]` declaration for both targets; it is not a kernel link test.
