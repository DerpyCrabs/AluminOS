# Actual rendered Ladybird document — diagnostic evidence

Spark2 runner `/tmp/aluminos-browser-burst-guest-01`, invocation
`run-1793060785851427328-1477391`, guest
`x86_64-browser-1793060787907217037-1477391`.
Reviewed ELF SHA-256:
`7a1ced85f54bdcdcaf2d87a36176fff5ae83a638ec929cd919fe9d9a2a07ba84`.

Parent visually inspected the actual 280-second QMP `display.ppm` (PNG is a local
lossless conversion). It shows “Ladybird on AluminOS”, the host HTTPS nonce,
System IME / System clipboard labels, two empty text areas, and “Waiting for typing
and copy/paste”. The image is the real browser surface, not a generated preview.
Serial records actual C++ HTTP delivery 200 / 2002 bytes / finish=0, followed by a
separate 400 response. No mapping fatal recurs in this run.

The command exits 1. `result.txt` preserves timeout=true, no acknowledged quit,
and browser verifier unavailable. The older panel pixel check fails against the
new page, as expected; it is not weakened or counted as success. No final clock,
input, clipboard, IME or whole-browser acceptance is claimed. This proves visible
rendering for the retained diagnostic only. Original failed guests remain intact.

Full sequential kernel-source deltas, compile logs, archive pins and ELF are in
runner `diagnostic-linked-input/`. The host source manifest describes the reused-ELF
diagnostic harness, not a fresh kernel build. The exact bounded mapping source,
checks and independent review are recorded in adjacent `../owned-burst/`.
