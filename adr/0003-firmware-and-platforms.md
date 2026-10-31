# ADR-0003: Limine and uACPI on both bootstrap platforms

Status: ACCEPTED for M0 bootstrap only — see `audits/2026-10-26-bootstrap-final.md`.

Use Limine on aarch64 and x86_64 and discover ACPI exclusively through uACPI.
The primary development path is aarch64 QEMU virt with KVM on spark-3; secondary
is x86_64 q35 with TCG on spark-2. Spark-1 is also authorized for development,
builds and tests in isolated work directories. These explicit current
constraints supersede GOAL.md's older x86-only/KVM-first platform wording.
Architecture code belongs in arch/aarch64 or arch/x86_64; board behavior belongs
in board/. Host build/runner tools may select architectures. Do not introduce a
second hardware-discovery path through hardcoded UART addresses or device trees.

Bootstrap compiles pinned uACPI C in barebones mode behind a Rust interface.
This is the deliberate firmware-library exception to Rust-native implementation,
not general permission for C system components. The vendor tree has revision,
license and local patch provenance; the bridge remains first-party audited code.
Table discovery is not AML execution: allocation, locks, interrupts, PCI and
full uACPI runtime callbacks are absent. Parsers validate table payloads after
uACPI discovery; they do not independently enumerate firmware tables.

SPCR supplies the console descriptor. q35 receives a board-generated SPCR table
because the selected firmware does not supply the required descriptor. This is
synthetic test-platform firmware data, not proof of hardware portability. Keep
injection under board/qemu-q35 with checksum/shape tests; never add a kernel COM1
fallback. Boards validate UART kind and GAS fields before hardware access.
Aarch64 uses firmware-described PSCI shutdown; q35 uses board-only debug-exit.

Tradeoffs: one firmware path reduces divergence, but barebones operation and the
upstream error-propagation patch need independent review and upgrade tests.
Firmware absence/corruption must fail explicitly, not invent hardware defaults.
