# Foreign-entry context gate

Spark3-only checks, x86 target only (host tests run natively on Spark):

```sh
cargo +nightly-2026-10-26 test --manifest-path tests/foreign-context/Cargo.toml -j8
```

The arithmetic predicates failed first on missing APIs and then passed. They
reject an uninstalled controller, the wrong CPU, hardware IRQ depth, poisoned
Host, deferred SCI callback and deferred work callback. They do not construct a
fake BootstrapHost. Production `foreground_available()` independently uses the
Host's existing atomic borrow exclusion and returns false on busy instead of
asserting. It permits nested foreground allocation masks.

The parent callback must short-circuit
`arch::interrupt::is_foreground_context() && host.foreground_available()`.
This is the admitted sole-CPU xAPIC environment, not a general SMP/NMI execution
model. Fatal exceptions do not return to application code. Every ordinary IRQ
entry remains assembly-only and increments/decrements the depth counter around
its complete handler, including spurious IRQs. APIC identity is published only
after successful controller installation; before that the check fails closed.

Actual x86 `test-threads` release compile/link passed in
`spark-3:/tmp/aluminos-foreign-native`; disassembly confirms both locked depth
updates on the live handler and unchanged register/frame restoration. Saved logs
and disassembly are under `evidence/`. No guest was run. Parent activation,
unsafe-budget review and runtime verification remain pending. The Host adds one
unsafe shared-State read under its existing admission atomic; the architecture
adds a no-mangle attribute for the assembly-visible atomic, no unsafe block.
