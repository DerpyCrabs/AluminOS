# x86 retained device diagnostic: ordinary denial, no serial loss

Scope: `device-focused.1EljqfED`, invocation
`run-1793038526902295234-1360819`, guest
`x86_64-display-1793038538711707225-1360819` on Spark2 (`spark-a862`).
No build, implementation edit, broad test, agent or commit. One focused x86 TCG
run. Original inputs and failure logs were hashed before and after and unchanged.

## Finding

The premise that this retained serial log ends at LAUNCH is incorrect. Both the
original Spark2 log and its existing local evidence copy already contain:

```text
AluminOS: LAUNCH contract=verified
AluminOS: ACPI runtime failure=Device(Claim { stage: BusMasterEnabled, source: Denied })
AluminOS: ACPI diagnostic begin
...
AluminOS: ACPI diagnostic end
AluminOS: TEST FAIL
```

Original serial SHA-256:
`4ddc6fdc3142ac659287a4083b80c5c5dbadfec715cdc3f19771418a6b563bbc`.
ADR0030's missing-output statement is contradicted by the retained evidence for
this specific derivative. Earlier derivatives were not investigated here.

The one diagnostic run reproduced this complete failure sequence and exit 35,
without timeout, in 36.945 seconds. `-d int,guest_errors` recorded 269 vector
`0x20` interrupts and four vector `0xf0` interrupts, zero `check_exception`
entries, and no CPU exception vectors. Six rejected reads at `0xFED40000`,
`0xFED40030`, and `0xFED40014` occur at the start of the trace; they do not
establish a fatal CPU exception. No fatal breakpoint or serial instrumentation
was needed.

Retained `source/kernel/src/main.rs:437–447` prints the observed failure and
diagnostics, drains the console, and calls `board::exit(false, ...)`.
Retained `source/board/qemu-q35/mod.rs:26–31` writes `0x11` to the configured
isa-debug-exit port `0xf4`, producing `(0x11 << 1) | 1 = 35`.
The complete serial sequence and exception trace establish ordinary failure
exit, with no evidence supporting the proposed fatal exception/stack overflow.

Retained `source/kernel/src/acpi_host.rs:947–976` authenticates live identity,
command, BARs and subsystem against inventory, then selects `BusMasterEnabled`
when inventory command bit 2 is set, before `dma_off` performs another live
command read (`:859–862`). Thus x86 independently establishes an initially
busmaster-enabled authenticated command and the DMA-off admission denial.
The compact output does not expose the full command value or BDF; do not infer
ARM's `0x0006` as the x86 value. BAR sizing and permanent ownership occur later
and were not reached. Successful claim/reset/DMA acceptance is still blocked.

## Reproduction and retained evidence

Remote diagnostic directory:
`spark-2:/home/crab/Projects/AluminOS-runs/device-x86-diagnostic.20261026T212204/`.
Local copy:
`target/remote-evidence/spark-2/device-x86-diagnostic.20261026T212204/`.

Before launch, verified all retained FAT entries against `image.sha256`, firmware
CODE and pristine VARS against `firmware.sha256`, the exact retained QEMU binary,
the ROM manifest, and every ROM entry. Kernel SHA-256:
`b569f7ab64a595043f6d5d5e7dbedbba2899b884cbbd53f977575ccface7b826`.
QEMU SHA-256:
`f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.

Used the original read-only FAT tree and retained QEMU/ROM/SPCR files. Created
fresh writable VARS from the hash-matching pristine template, and a hash-matching
CODE copy in the new directory. Original machine, CPU, memory, devices and TCG
arguments were preserved. Diagnostic-only differences: removed `-S` and the old
QMP client socket so the guest starts directly; added `-d int,guest_errors -D ...`;
captured stdio directly into the new serial log, stdin `/dev/null`. This is a
diagnostic guest run, not a repeat of display acceptance or scanout checks.

`argv.json` / `command.txt` retain the exact diagnostic command;
`original-inputs.before.json` hashes the original guest files, FAT and source
manifest; `firmware.before.json` records initial firmware hashes; `result.json`
records exit, duration, host and unchanged-input verification; `outputs.sha256`
hashes the collected outputs, including the complete `interrupts.log` and
`serial.log`. The copied outputs were hash-verified locally.

## Handoff

No source fix is justified for serial loss by these artifacts. Investigate the
x86 firmware-to-kernel handoff and device quiescence precondition next; clearing
busmaster alone does not prove outstanding DMA drained. No implementation change
is made by this report. Per the subsequent user instruction, further target
builds/tests/runtime evidence are x86-64 only; existing ARM source is preserved
and ARM observations remain background. No Spark1 use.
