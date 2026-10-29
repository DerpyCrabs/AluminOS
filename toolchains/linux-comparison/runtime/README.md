# Actual Linux guest benchmark runtime

Prepared on Spark3. No Linux benchmark result is claimed yet.

`prepare-server.py` authenticates and serves the same official 563-file
Speedometer 2.0 tree as completed AluminOS run.vyFjD4ys, with the same valid
certificate and strict static server. Its independent request logs preserve
Linux traffic. `setup-guest.sh` installs that CA, exact packaged fonts and
aliases, and maps the identical HTTPS origin to the fixture server through
real guest TCP/TLS. It does not disable certificate/name/time validation.
The DNAT rule is volatile and must be reapplied after guest reboot.

`start-desktop.sh` starts a cookie-authenticated, local-only Xorg server inside
the VM. Use the software-only virtio GPU launch profile and actual QMP output;
no host browser, virtual web renderer or synthetic screenshot is involved.
Runtime benchmark profile is 1vCPU/2GiB. Build profile is never a result.

The genuine upstream WebDriver service can launch the visible Qt browser with
`--force-cpu-painting --listen-address 127.0.0.1 --certificate <fixture CA>`.
Its upstream launch flags also enable popups/autoplay, disable scrollbar
painting and site isolation, and force a new process. These must be recorded
as comparison differences, along with `navigator.webdriver`. Physical Start
Test input is sent through QMP; no benchmark timing callback is installed.
`collect-result.js` copies the same read-only completed-result observer used
by the AluminOS derivative10, including its 10/16/480 completion gates. Execute
only after the actual result screen appears, retaining returned original JSON.

Use `FONTCONFIG_FILE=/res/fonts.conf`, DPR1 and zoom1. Measure actual content
`innerWidth/innerHeight`; outer Qt window dimensions are not the viewport.
The required content viewport is 960×668. Record actual browser executable,
services, compiler, source patches, libraries, fonts, launch flags, machine
profile, screenshot, physical input, full official result and server requests.

`start-browser.sh` refuses the temporary build CPU/memory profile. It starts
the real WebDriver process and lets that service launch the genuine visible
Qt Ladybird session. Source/configuration and complete service journals are
retained separately. No browser is launched by this scaffolding until its
actual binaries exist.

`start-session.sh` chooses 1024×768 at60Hz, matching the retained AluminOS
framebuffer dimensions. The browser content viewport is independently matched
to960×668. Initial desktop readiness was checked at1280×800 before this final
resolution selection; preserve that distinction in setup evidence.

## Current performance run

The user superseded the2GiB comparison constraint after a retained Linux OOM:
use **1vCPU/8GiB** and the identical accepted Linux binaries. Memory diagnosis
and instrumentation work were stopped. `start-browser.sh` now checks this
performance profile. Historical2GiB failures remain separate; do not compare
RAM consumption as the user's requested objective.

The first Linux run exposed excess connection closure by the original static
fixture. `server-queued.py` is a minimal authenticated derivative, retaining
four TLS workers,10s timeouts, certificate and exact official asset hashes.
It permits one bounded accept-loop waiter instead of dropping that handshake;
`server-queued.patch/json` retains the exact change and identities. Successful
queued waits were measured below5ms in the corrected run. This serving policy
difference from the completed native run must accompany the comparison.

WebDriver uses `/home/aluminos/.al-run` (private0700) for runtime sockets:
`/run/user/1000` disappeared with SSH logout, while the initial long workspace
path exceeded Unix socket address length. Both failed launches are retained.
APT daily/upgrade, man-db and fstrim timers are stopped during measurement.
The actual benchmark remains default10iterations/16suites/480steps with no
workload, callback, clock or score replacement.

## SMP comparison preparation (2026-10-28)

The explicit `smp` VM profile selects4vCPU/8GiB. `vm/launch.py --pinning
5,6,7,8:9 --affinity-evidence <new-directory>` starts an owned stopped QEMU,
queries actual vCPU thread IDs and applies the same pre-cont affinity helper
as AluminOS. The default helper is `xtask/qemu_affinity.py` from this checkout;
`--affinity-helper` supplies its retained copy for remote setup. Every old
unpinned profile remains available. `start-browser.sh 4` validates the actual
4CPU guest; its default remains1. TLS fixtures must be current at guest wall
clock time, and each server start needs a fresh request-log directory.
SMP scores and acceptance belong in tests/runtime-performance/smp/.
