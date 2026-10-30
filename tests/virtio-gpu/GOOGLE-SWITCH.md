# Google after sing-box connection switch

The user authorized using this desktop's subscription settings on all Sparks.
The active desktop outbound was copied as `proxy` on spark-1, spark-2 and
spark-3. Existing DNS, routing and TUN settings were preserved. Candidates were
validated before activation; root-only original configuration backups remain
on each host. All three services are active and Google HTTPS returns 200.
No credentials or subscription URLs are stored in this repository.

Native `browser-gpu-smp`, frozen browser candidate, was then booted on spark-3
without the latency-fixture flag. Inspected screenshots show the Google home
page, submitted search results, then scrolled results with loaded images.
QMP input requested `aluminos`; the displayed submitted query is `alumino`, so
this run establishes network/search/scroll rendering, not lossless key delivery.
The static address bar still shows the initial URL. No browser ABI change was
made to resolve these existing interaction limitations.

Raw evidence is in `evidence/google-switched`: home/search/scroll PNGs,
serial and input logs, sanitized host service checks, capture hashes and
zero-copy counters in summary.json. The launcher remains diagnostic and its
hardcoded Google acceptance gate does not itself grant success. This manual
rendered check does not establish I12 latency parity.
