# KVM wall-clock implementation checkpoint

Source/ownership review: [ADR0135](../../adr/0135-x86-kvm-wall-clock.md).
The new explicit build selector is `ALUMINOS_X86_WALL_CLOCK=kvm-pairing-v1`,
only for build-only x86 BrowserGpu + shell/input. It leaves legacy policies,
native000867, defaults and current images unchanged. The initial checkpoint built no image and executed no guest.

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
and authenticated complete runtime argv/bundle proof. The following host adapter checkpoint implements that admission separately;
no runtime qualification follows from host checks. No QMP peer replacement,
source/performance/default or native archive change is part of this checkpoint.

## Host adapter checkpoint

`prepare_workspace` alone admits the fresh contract; generic mode callers stay
legacy-only. Selection authenticates the closed image, launch contract, actual
build features and eight reviewed guest source hashes. Ambient selector variables
cannot select a runtime policy. Legacy images03/14/15 still select the exact
legacy450 predicate.

Before a future guest, prepare the mind-only native validator (private pinned
Rust/Cargo, two jobs):

```sh
python3 -B tests/x86-platform/prepare_clock_validator.py
python3 -B tests/x86-platform/test_clock_cli.py
```

Preparation refuses an existing `target/kvm-clock-validator`; preserve any prior
version before preparing another. The immutable binary manifest pins all xtask
Rust sources, literal include inputs, Cargo inputs and compiler. Runtime invokes
its early `verify-clock-evidence` action without provisioning or compiling.
Initial admission preserves timestamp/certificate checks and is explicitly not
final qualification. Fresh final evidence delegates to the existing Rust fresh
window validator; legacy final evidence delegates to the existing450s validator.

The observer starts before serial creation, requires an empty-file handshake,
and binds the actual owned process/argv/stdout inode before reading output. It
retains serial byte offsets, raw read hashes, realtime/monotonic intervals and
producer identity. Gaps/partial lines over2s, accumulated backlog, truncation,
replacement or producer changes reject qualification. Final records must match
the retained raw serial and actual read intervals. No retrospective host bracket
is attached. Mandatory initial and actual beyond450s samples remain required.

Qualification, same-peer QMP quit and reap have separate retained outcomes;
qualification failure cannot skip quit/reap. Final cleanup preserves an existing
native/helper failure while retaining observer and cleanup failures separately.
There is no second QMP peer, guest change, image16 or actual hypercall execution
in this checkpoint.

Mind reproduction (no VM):

```sh
python3 -B tests/x86-platform/test_clock_observer.py
python3 -B tests/x86-platform/test_kvm_modes.py
python3 -B tests/shell-workspace/test_launch.py
cargo test --locked -p xtask --test clock_evidence --test x86_wall_clock
python3 -B scripts/arch-check.py
```

Raw logs: owned mind tree `artifacts/platform/clock-adapter01/`: observer04
(10 controls), image02 (7), workspace01 (30 combined workspace controls), rust02
(3 evidence +6 fresh window), cli01 (4 actual binary cases), policy02. Actual
non-VM serial producer evidence is retained under `target/clock-observer-controls`;
CLI inputs/results under `target/clock-cli-controls/validator-ekro3eot`.
Validator binary SHA256 is
`8029f7a3f578ca45efe41e9883e9922c6c0717e96268a23201e54f09bb60fd84`.
Its exact source manifest stays beside it; later source changes require a newly
prepared validator. Initial rust01 (known pre119087d3 registration borrow error)
and policy01 (incomplete copied source set) failures remain retained. These are
host/model controls, not guest clock qualification.

After rebasing onto main `bca2ef61` (including ARM AltTab controls), affected
workspace42/image7/source-policy controls passed on mind. Logs are
`{workspace-rebase02,image-rebase02,policy-rebase02}.log` in the same archive.
Executed rebased source is retained at
`target/clock-adapter-rebased02/AluminOS-platform-20261031-d4420fc8`.
The earlier CLI binary manifest SHA256 is
`9fb3776eabb86702bfd06ddd7ad7dd62c4259d2d87873101ac4bbb91165b4558`;
its source pins predate this rebase, so runtime must prepare a new validator.

Coordinator review independently ran observer10, image7, workspace42, Rust9 and
the four actual CLI cases on mind. A new regression then showed that a stopped
read history could leave an unobserved 27-second tail. Final fresh qualification
now requires a read within two seconds of finish; image/runtime hashing stays
inside observation, and validator execution has a ten-second timeout so cleanup
can proceed. The legacy450 predicate is unchanged. Raw independent checks and
the tail red/green are in `AluminOS-clock-parent-review-20261101/` under
`target/clock-adapter-parent01/`; initial image-test setup rejection was retained
before using its separately archived, correctly named mind checkout. No guest
or actual hypercall has run in this review.
The architecture-independent protocol/evidence/observer controls are registered
in host checks. The inert x86 instruction probe is dispatched only on x86 and
independently refuses execution outside the assigned mind runner.

## Image16 build-only checkpoint

Image16 preserves exact image15 guest sources except seven reviewed clock files:
x86 architecture module/protocol, Q35 module/network/contract, kernel feature
manifest and BrowserGuest construction/wall hook. FrameOwner and both theme
failure diagnostic files remain byte equal. The Cargo manifest also retains the
reviewed inert activity-feature declaration; the actual feature closure excludes
both idle features, SMP and local-desktop. All8555 other baseline files are equal.
The only three host build changes are minimal reviewed xtask clock-selection
hunks/module; runtime tools use a separate full `ffc3ad1e` host snapshot.

Spark2 owned tree: `target/clock-image16-source`, invocation
`run-1793498644264717560-1713471`. Build used the same pinned SDK/compiler,
assets4607, native000867 and Limine as15, with two jobs and build-only xtask.
All78 native archive/bridge/resource leaves equal15. Occurrence-aware comparison
with the native predecessor retains269 JS members/order and exactly four changed
occurrences9/27/85/264. UI/resources, C++ provenance and generated header closure
are equal. C++ commands differ only in authenticated invocation/output paths;
four rebuilt project objects differ and both hash maps are retained. Linked theme
status5/logging and both hypercall instructions were inspected statically.

Mind image: `target/image16-clock`; ELF:
`target/clock-image16-elf/aluminos-kernel`. SHA256 respectively:
`f182b87bcc77caa6a8691df43d1790f92f5db9e64ba27cd8344b967772e7b3c0`
and `7b637f148588bea837f5d0c35d9f6ac54f8e4c2a45d7141c4f3d6f3fd7d9543e`.
Reviewed host source/tool are isolated under
`target/image16-host/AluminOS-platform-20261031-d4420fc8`; the newly built validator
passes four actual CLI controls. Runtime admission confirms unchanged CPU,
devices and bundle, and initial certificate/timestamp/topology admission only.
No QEMU, TLS fixture or actual hypercall was executed. Final qualification is
false; image15 failure and historical fatalities remain open.

Executed recipes and full command/source/native/tool manifests are retained on
Spark2 in `artifacts/x86-context/image16-prep/` and `image16/`, and on mind in
`artifacts/platform/{clock-image16-review,clock-image16-admission01,image16-host}`.
Recipes refuse reused output trees. Failed prep01 (patch backup rejected by the
closed-set guard) and qualification01 (Cargo OUT_DIR fingerprint normalization)
remain beside the passing prep02/qualification02 evidence. No default changed.

## Image16 bounded guest qualification

The single authorized mind run passed20 physical cycles, all six palettes,
retirement/reopen4 and458 stages, followed by same-peer quit/reap0. Retained-frame
replay independently passed all160 clear/type phases using actual target-window
completion, current editor selection and fresh body/overlay/rendered change.
View4 reopened with native status0; the theme error branch did not fire.

Actual initial KVM pairing reported status0/reason1. A separate status0/reason2
sample was recorded at450007643890ns from the source origin. The reviewed Rust
final validator returned `qualified:true` over9 native records/9507 continuous
serial reads and479497421079ns host elapsed. Maximum actual polling interval was
75658935ns; last read to final qualification finish was29831921ns. Clock quit,
observer and owned-cleanup error sets were empty. QMP records one quit followed
by SHUTDOWN and ACK; the fixture was owned-terminated/reaped (-15).

The separately named diagnostic-copy runner differs at exactly two native-failure
checks: preserve the original serial error, attempt same-peer diagnostics before
raising, retain diagnostic failures. Extracted production wait() controls passed
both markers/pre- and post-capture, diagnostic exceptions, success and timeout.
Original helper `ea606124...`, copied/executed helper `f6e7327c...`, validator
`5b0ffbc2...`; complete hashes/closed host sets are in the once-only receipt.
Post-run audit confirms the original frozen host, diagnostic copy, image, ELF
and tool unchanged; only the owned runtime FAT boot timestamp was refreshed.

All raw output remains in the mind owned tree at
`target/image16-diagnostic-copy/AluminOS-platform-20261031-d4420fc8/artifacts/platform/x86-workspace-clock20-16`.
Claim, argv, native-input audit, observer metrics, post-run pins and lossless
capture encodings are under `artifacts/platform/clock-image16-launch01/`;
diagnostic regression/diff/closed-copy receipt under
`artifacts/platform/clock-image16-diagnostic-prep01/`. Input audit SHA256:
`a0c093fff33adb72c5d7302b146839bc4cdc6bd4bbc1fcd9117f15f50b44e889`.
The initial prelaunch bytecode-audit failure/cache is quarantined separately;
no guest was started by it. Original failures15/14/05 remain retained.

Inspected actual stack-resume input, cycle20 simultaneous tiled c/Source:c,
default-light palette and fresh empty reopened view4 captures. Parent separately
inspected the tiled/reopened captures and actual validator/QMP/cleanup receipts.
This qualifies only this pinned native000867+fresh-clock single-CPU image16,
not general stability, historical fatal causality or any default promotion.
