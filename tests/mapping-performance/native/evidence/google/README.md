# Improved mapping: genuine Google interaction

Spark3 run.JGYd5VMe / run-1793121788966413998-4183771 /
aarch64-browser-google-1793121814594940099-4183771.

Parent inspected actual guest QMP frames: Google public HTTPS consent page,
physical scrollbar dragging and consent rejection, homepage, physical typing
`aluminos` + Enter, image results and physical scrolling to text results.
search.ppm/png and scrolled.ppm/png are actual guest output. Original physical
input/QMP records, serial observations, source/artifact hashes and configuration
are retained. No injected navigation, mocked network or substituted renderer.

Manual interaction acceptance only. The automated diagnostic still reports
unverified and exits1; its original result is preserved. After visual checks,
only this exact QEMU process was stopped with SIGTERM; manual-stop.json records
identity and reason. No new Speedometer score. The existing Linux VM/browser
were preserved and its official HTTPS fixture restored with fresh logs at
/home/crab/Projects/AluminOS-linux-comparison/runtime/after-mapping-performance.l8kvyx9u
(PID36465 at restoration).
