# Completed genuine Speedometer2.0

**Official displayed result:7.046 runs/minute.** Parent inspected the actual
ARM guest result screen; the original native observer JSON records10iterations,
16enabledsuites and480completedsteps. No shortenedworkload, injectedstart,
forcedGC, rewrittenassets, simulatednetwork or hostbrowser was used.

Run: spark-3 run.vyFjD4ys / run-1793106290699180695-1358240 /
aarch64-browser-speedometer-1793106321346727133-1358240.
Source/build/fullguest evidence remains immutable in the remotecheckout and
local target/remote-evidence/spark-3/run.vyFjD4ys. The original resultJSON is
retained byte-for-byte with its original SHA256; result.png is the actual final
QMPscreendump convertedlosslessly fromPPM. PhysicalStartTest input is retained.

Configuration: native genuineLadybird/C++ inputs13, LLVM19.1.1/pinnedRust,
aarch64 virt-8.2/KVM/hostCPU/1vCPU/2048MiB,960x668 CSSviewport/devicePixelRatio1,
ownedRAM-backedresources and realnativeTCP/TLS HTTPS at
https://aluminos.test/speedometer/. Official WebKit revision
67c14ad5dc159daa71b48d3a5a6d354edd87d7b2, subtreeSpeedometer2.0,
manifest72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f.
ExactQEMU/firmware/slirp/archive/source pins and servedrequestlog are retained.

This is the instrumented development profile: mapping/GC/slab/thread diagnostics
are enabled, presentation is software-rendered, and owned mappings retain their
full root/publication checks. The score describes this configuration only.
MAP4096, TABLE2048, physicalpartition8704, VAholes4096, TLSquarantine256;
bootstrap4MiB/initialowner8MiB/worker4MiB,2MiBremainingmappingguard.

The final gauge artwork was checked against the unmodified upstream gaugePNG;
its horizontal labels/fannedticks are upstreamstyle, and the orange needle
angle agrees with7.046. Final screenshot is visually reviewed.

**Harness limitation:** resultJSON validation and capture completed, but owned
QMPquit ended with Connectionresetbypeer. The existing automated diagnostic
classifier consequently remains unverified; its output is retained unchanged.
Manual benchmark completion and rendered review are separate from that process
exitstatus. No automaticpassingclassification or benchmarkresult was fabricated.

A subsequent focusedhostfix handles the observed acknowledgedquit transportreset
without changingvisualclassification. ThreeSpark3tests include exactretainedQMP
tail replay andnegativecases; evidence is toolchains/speedometer-2.0/evidence/
result-retention/qmp-reset/. This does not rewrite the originalrun'sexitstatus.

Comparison follow-up: both this retained run and the Linux comparison emit30
Inferno `_unmounted` JavaScript exceptions. The official summary/480-step
completion remains genuine, but this is not a clean compatibility pass. The
optional shared `/resources/statistics.js` asset was not served; upstream
skips confidence formatting when `window.Statistics` is absent. The original
mean/iteration JSON and empty confidence field remain unchanged. See
`toolchains/linux-comparison/evidence/comparison/` for the qualified comparison.
