Current evidence is in `../proof-invtsc/`; the original run below remains
historical evidence in `../proof/`. Patch 0003 adds complete invariant-TSC
capability checks and preserves the earlier test patch unchanged.

# Finite acceptance and evidence

All compilation and execution occurred on **Spark2**. No local QEMU execution,
Spark1 work, AluminOS full matrix, installed-QEMU replacement or commits.
`build.sh` exercises the following once for the final patch/binary; raw outputs
are retained in `../proof/`. `commands.json` records guest/configuration argv.

| Check | Result / evidence |
|---|---|
| Same CPL0 guest on unpatched 8.2.2 | Red: missing CPUID feature, guest assertion, exit 3 (`guest-unpatched.log`) |
| Patched CPL0 guest | Green, exit 1 plus `ALL PASS` (`guest-patched.log`) |
| Feature-off guest | #GP on both deadline RDMSR/WRMSR, ordinary countdown works (`guest-off.log`) |
| Coherent clock | CPUID 0x15 = 1:1, 1 GHz; RDTSC brackets RDMSR(TSC); writable epoch; independent HPET period/progression comparison |
| RDTSCP | Additional `rdtscp=on` guest brackets RDTSCP between RDTSC and RDMSR(TSC) (`guest-rdtscp.log`) |
| Delivery | Future/equal/past target; readback; HLT wake; one interrupt and MSR clear; EOI and another arm |
| Updates | Zero cancel; earlier/later rearm; mask/unmask; IF and TPR blocking; pending interrupt survives cancel; EOI priority behavior |
| APIC registers | Initial-count write ignored/readback preserved, current-count zero, divider-independent deadline, mode-change disarm, countdown restart; TSC write must not cancel countdown |
| Epoch/arithmetic | Forward/backward TSC writes reevaluate; UINT64_MAX far future; near-u64-limit real delivery |
| Pause | QMP stop for two host seconds with one virtual second deadline; resume, HLT delivery within the virtual deadline window (`guest-pause.log`) |
| Reset/INIT | Armed timer cleared across QMP system reset and self-INIT, followed by guest restart (`guest-reset.log`, `guest-init.log`) |
| Configuration rejection | SMP/maxcpus, icount, non-1 GHz including fractional-kHz truncation, other CPU/machine, TSC_ADJUST, x2APIC, VMX/SVM, incoming migration, disabled deadline feature: all exit 1 with explicit diagnostic |
| qtest control plane | QMP migration and HMP savevm rejected by non-migratable VMState sentinel; system reset accepted (`qtest.log`) |
| Focused unit checks | Actual shared delay/due helpers, 100 boundary pairs, one-ns-before vs exact target, zero cancellation, unsigned wrap, backwards-epoch rebase (`qtest.log`) |
| Linux same final binary | Actual sysfs `lapic-deadline`; 20 nanosleeps; LOC 2733 → 2782; clean poweroff (`linux.log`) |

The CPL0 payload is multiboot ELF32 with its own GDT, IDT, #GP and interrupt
handlers. It executes real RDMSR/WRMSR/RDTSC/HLT and LAPIC MMIO, with MFENCE
ordering after LVT writes. No host-side injection of deadline completion,
QEMU guest detection, kernel timer stub or direct guest-handler call. The
INIT test uses an architectural self-INIT; its host qtest SIPI is restart
assistance, not a fabricated timer interrupt. This BSP/firmware restart test
proves deadline clearing; it does not claim an independently measured INIT
TSC-retention interval through firmware. The epoch is in QEMU's INIT-preserved
CPU state region, while RESET establishes a fresh zero-based epoch.

Exit codes: isa-debug-exit maps guest success value 0 to process **1**, and
assertion value 1 to process **3**. Markers and exit codes are both required.
Feature-off #GP count is asserted by the guest. An unexpected fault exits 255.
Each normal process has a 25-second host bound, configuration failures 5 seconds,
QMP phases 5–10 seconds, qtest 30 seconds, Linux 40 seconds. Guest IRQ waits have
a generous two-second virtual limit; HLT hangs are bounded externally.

The qtest arithmetic cases use explicit virtual counter inputs, including
signed/unsigned boundaries. They do **not** run an entire TCG CPU under qtest's
synthetic clock accelerator. Actual no-early-delivery assertions additionally
compare the architectural RDTSC value recorded by the CPL0 interrupt handler
with the programmed target. No hardware latency or performance claim follows.

Source duplication is intentional for review: `guest.c`, `start.S`, `link.ld`
are also added by patch 0002 under QEMU's `tests/tcg/i386/system/tsc-deadline/`;
`build.sh` uses `cmp` to reject divergence. `tsc-deadline-test.c` and Meson
registration live in patch 0002, compiled through QEMU's own qtest build.

Linux uses the same binary, machine, accelerator, CPU, single-vCPU count,
128 MiB RAM, bundled firmware, default board devices, serial console and
isa-debug-exit device as the primary CPL0 test. Only kernel/initrd/boot arguments
change. Its exact command and hashes are in `linux-command.txt` and
`linux-artifacts.sha256`. Neither the guest nor the Linux test exercises the
parent's OVMF/AluminOS fixture; both-backend AluminOS arm/cancel/rearm/idle-wake,
interrupt integration and memory/display regression gates remain with the parent.

## Corrected capability run

`capability-frozen-red.log` records actual CPL0 CPUID on the untouched frozen
binary: CPUID1 ECX `81982201`, EDX `078bfbfd`; extended maximum `80000008`;
CPUID80000007 EDX `00000000`. It fails the invariant-TSC assertion with exit 3.
The same capability-only ELF on the candidate reports EDX `00000100` and passes
with exit 1. The guest also checks the basic leaf maximum, TSC/deadline bits and
complete 1:1 / 1 GHz CPUID15 tuple. Feature-off checks assert invariant TSC is
still absent.

All previous focused deadline/clock/control-plane tests pass on the candidate.
Linux selects lapic-deadline, completes 20 sleeps, and increases LOC **2810 →
2860** on that same binary. The exact command, firmware/payload hashes and logs
are retained in `../proof-invtsc/`. The build used at most eight concurrent jobs;
no original source or binary was overwritten, and no AluminOS matrix was run.
