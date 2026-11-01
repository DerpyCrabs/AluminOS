# KVM wall-clock implementation checkpoint

Source/ownership review: [ADR0135](../../adr/0135-x86-kvm-wall-clock.md).
The new explicit build selector is `ALUMINOS_X86_WALL_CLOCK=kvm-pairing-v1`,
only for build-only x86 BrowserGpu + shell/input. It leaves legacy policies,
native000867, defaults and current images unchanged. No image16 or guest exists.

The owned RAM source returns a fresh synchronous UTC/TSC pairing. Its first
sample must pass launch freshness before Services publication. Reads retain
zero allocations/HostState borrowing, exclusive fixed-home/masked access and
no fallback. Recording happens after the source guard ends and includes the
first actual sample beyond450s separately from minute cadence.

Reproduction on mind's isolated `target/kvm-clock-checkpoint-source01` copy:

```sh
rustc --edition=2024 --test arch/x86_64/wall_clock.rs -o target/protocol-tests
target/protocol-tests
python3 -B tests/x86-platform/test_clock_abi.py
python3 -B tests/x86-platform/test_clock_evidence.py
cargo test --locked -p xtask --test x86_wall_clock --test x86_candidate --test network
python3 -B tests/board-network-clock/test_clock.py
python3 -B scripts/arch-check.py
```

Use the existing private pinned Rust compiler/Cargo home. Passing checks are
retained and must not be repeated without relevant changes. Mind logs are
`artifacts/platform/kvm-clock-checkpoint01/{protocol03,abi01,evidence-hook01,selector-host03,legacy-policies01,architecture03}.log`.
Inert ABI and evidence-hook binaries/raw source remain under `target/x86-clock-abi`
and the isolated copy's `target/clock-evidence`. Failed initial source-policy
metadata checks remain. Spark2 full kernel typecheck command/source pins and
`kernel-check01.log` are under `artifacts/x86-context/kvm-clock-checkpoint01/`.
No executable x86 test ran on Spark2.

Before any runtime use, separately review the existing `kvm_modes` contract
admission hunk, selected-policy host sample/certificate/time validation and
workspace result gate. They must select policy from authenticated image contract
and source/feature pins, never ambient environment. The legacy final450s gate
must remain. The new pure validator must receive actual native clock records with owned bounded per-record UTC brackets
and authenticated complete runtime argv/bundle proof. Current adapters are
unchanged and reject this new contract, so the selector cannot admit an
unqualified runtime. No QMP peer replacement, source/performance/default or
native archive change is part of this checkpoint.
