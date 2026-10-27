# Verified native ARM Google form search

Manual guest verification: run.lcbIEqAX / run-1793108102691585768-1695232 /
aarch64-browser-google-1793108131748082461-1695232 on Spark3 KVM.

The genuine native Ladybird browser loaded Google's public home page over real
DNS/TCP/TLS/HTTPS. Physical QMP input scrolled the consent dialog, selected
“Alle ablehnen”, clicked the actual Google search box, typed “aluminos”, and
pressed Enter. Google's own form and scripts navigated to its real search URL.
Native DOM observations reported the search title, URL, and readyState complete.
The guest displayed matching images and text results, including ShopAluminos,
Facebook, Wiktionary, Instagram, and Wikipedia. Screenshots and physical input
are retained; no host browser or substituted rendering was used.

After background loading settled, mapping and GC counters remained unchanged
for over a minute: last mapping sample 3680 live anonymous mappings, 221086
physical pages, 7680 cumulative maps; GC12 reported 59540504 live cell bytes and
3556 cached blocks. A further physical scrollbar drag changed the visible
results and produced another guest presentation at ns=521874659354800. No
native fatal, mapping failure, or guest fault occurred. The parent then stopped
this exact reviewed QEMU process with SIGTERM; this was a deliberate manual
stop, not a benchmark failure or an automated passing exit status.

Configuration: genuine inputs13, public-Google-only MAP/anonymous/VA-holes8192,
physical partition16896, TABLE2048, TLS quarantine256, 2GiB RAM/1vCPU/KVM,
bootstrap8MiB, worker8MiB, owner16MiB, remaining mapping guard4MiB.
Speedometer's completed profile remains4096/8704 and4/4/8/2MiB respectively.
The preceding run.UJ6cBs9u failed and remains separately retained.

The automated Google classifier still says unverified: it does not consume this
manual visual review. Raw classifier output remains unchanged. This evidence
accepts the requested navigation/search interaction, not all Google features or
unbounded browsing. Optional telemetry/AI requests may fail; the requested
ordinary search results are real and visible.
