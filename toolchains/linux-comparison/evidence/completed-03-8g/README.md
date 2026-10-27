# Completed Linux ARM Speedometer2.0 run03

Official visible score: **30.49 runs/minute**. The original browser-generated
JSON validates10 iterations,16 suites each,480 completed steps and960 finite
Sync/Async timings. `result.png` is a lossless conversion of the actual QMP PPM;
physical QMP pointer/button events started the test. The fixed read-only result
observer ran only after the result screen appeared. No benchmark callback,
clock, metrics, workload asset, host browser or screenshot substitution occurred.

User-directed configuration: Spark3 ARM KVM,1vCPU/**8GiB**,no swap; Ubuntu24.04.5,
Linux6.8.0-147-generic; pinned QEMU8.2.2 derivative and firmware. Display1024×768,
actual content960×668,DPR1,zoom1; software virtio GPU, Xorg AccelMethod none,
visible Qt Ladybird forced to Skia CPU painting. Exact argv is `command.json`.
The previous2GiB OOM is a distinct failed run, not part of this score.

The unchanged genuine Linux binaries are pinned in
`../build/vm/logs/attestation.json`: Ladybird source197c851802f23cf956800d8dfe5083e18a424490,
Clang19.1.1,Release/O3,LTO OFF,static engine,portable WebGL-off and literal-font
query patches. The exact native font resource archive/aliases are installed;
`fonts.sha256` records actual files. Standard Linux Qt/glibc/libstdc++ and
multiprocess services differ from AluminOS's native frontend/mlibc/libc++ and
cooperative runtime. AluminOS additionally had mapping/GC/slab diagnostics.

Real guest TCP/TLS fetched `https://aluminos.test/speedometer/` with certificate,
name and time verification (`acceptInsecureCerts:false`). The same official
563-file Speedometer2.0 tree is authenticated before serving and per response.
Queued admission keeps four workers and10s timeouts, replacing excess-connection
closure for Linux's concurrency. Exact server derivative/commands and all
request hashes are retained. The original AluminOS server had no waiting slot.

WebDriver launches the real visible browser; its standard flags enable popups
and autoplay and disable site isolation/scrollbar painting. `webdriver:true`
and the complete session/options are recorded. The private runtime directory
is `/home/aluminos/.al-run`,0700. Scheduled APT/man-db/fstrim timers were stopped.

## Interpretation limits

Both this run and the completed AluminOS run emit exactly30 Inferno `_unmounted`
JavaScript exceptions. They still reach the official summary and all480 steps.
These are genuine completed runs, **not clean compatibility passes**. The shared
`/resources/statistics.js` reporting asset was not served (400); upstream
`if(window.Statistics)` skips optional confidence formatting, so the original
confidence field is empty. The displayed arithmetic mean and all original
iteration/step timings are retained unmodified. Favicon400 is also recorded.
Do not claim a confidence interval or silently repair the original result.

`../comparison/` compares this8GiB Linux run with the retained2GiB AluminOS run
(7.046 runs/minute). It is a diagnostic platform-stack comparison, not an
isolated kernel measurement. No further memory investigation was performed
after the user directed8GiB for performance measurement.

The Linux VM remains running with the result visible. Access from the workspace:
`ssh spark-3 /home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh <command>`.
Private SSH key stays on Spark3. No commits were made.
