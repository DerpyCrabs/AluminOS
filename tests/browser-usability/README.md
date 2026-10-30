# Desktop regressions on Sparks

Run `reproduce.py --case-dir RETAINED_BROWSER_CASE --output target/usability/NEW`
on a Spark. Use `--fat-dir NEW_BUILD_FAT` to test a new kernel with the retained
pinned four-CPU launch. The script verifies launch identities and rejects local
execution.

Executable checks cover document load time, pointer latency, text against
FreeType using the shipped font, cursor shape and restoration over the body
and top strip, and clicking the address field then typing. Input follows
observed focus; QMP acknowledgement alone does not pass the interaction check.

`native-abi-regression.py --output target/usability/NEW_ABI` checks the native
Cxx floating-point ABI and the explicit softfloat negative control.

Both runners passed the desktop checks in `target/usability/vm-final-01/`:
3.27 seconds to complete the fixture document and 19–32 ms pointer latency.
These are TCG fixture measurements. Runner trees under
`/home/crab/Projects/AluminOS-runs/` are spark-2 `run.yAF9JeRQ` and spark-3
`usability.jR9ON2Oe`. Earlier failed runs and raw diagnostics remain in those
ignored/external archives.

The complete four-CPU desktop/HTTPS fixture passed on spark-2 in
`target/xtask/logs/run-1793384587716641122-591921/`; the preserved one-CPU Browser
passed in `run-1793384790860647392-629161/`. All 16 one-CPU images met their
expected verdicts on spark-3 (`target/usability/onecpu-*-01.log` and
`native-abi-02/`). SMP qualification is recorded separately in
`tests/runtime-performance/smp/x86/README.md`.

Generated logs, screenshots, source manifests and reports belong under ignored
`target/` or an external archive. Preserve failed runs.
