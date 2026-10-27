# Bounded owned publication correction

The retained table-error guest receives actual HTTP 200 / 2002 bytes / finish=0,
then fails with `OwnedMemory(x86 extension preflight: Manifest(Capacity))`.
The 512-entry manifest and 28 MiB maximum allocation remain unchanged.
Owned operations use 248-page chunks and a 256-write plan; legacy methods remain
bounded at 64. Exact source hashes are adjacent.

Spark2 retained source: `/tmp/aluminos-browser-callbacks.pJkFOnEr/source`.
Logs and immutable ELF: `/tmp/aluminos-browser-refresh-01/owned-burst*`.
ELF SHA-256: `7a1ced85f54bdcdcaf2d87a36176fff5ae83a638ec929cd919fe9d9a2a07ba84`.
Focused owned-burst/removal tests: 3 pass. The first saved test log fails a fixture
assertion because newly initialized tables did not force >64 publication writes;
prepopulating both PTs corrects that fixture. This is not a claimed production red.
Actual optimized x86 link and unchanged ELF layout verification pass.

Independent source/stack review: `audits/2026-10-27-browser-render-capacity.md`.
Reviewed bootstrap mapping chain is approximately 607 KiB inside the actual 1 MiB
request. Initial browser stack is 4 MiB; child mapping admission is unchanged.
Policy registers boot_store=16 and owned_burst=6, with no spare allowance.
No corrected guest or browser-render acceptance is claimed here.

The Spark2 source-policy check passes after exact budget registration. This
is a source-policy result, not a runtime architecture audit.

Focused corrected guest started in `/tmp/aluminos-browser-burst-guest-01`,
invocation `run-1793060785851427328-1477391`; guest
`x86_64-browser-1793060787907217037-1477391`. It reuses the exact reviewed ELF
and retains sequential source deltas independently of the diagnostic host snapshot.
Its browser acceptance gate remains unavailable; the timed screenshot is diagnostic.
