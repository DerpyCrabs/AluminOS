Exact native operation diagnostic, Spark2, 2026-10-27.
Runner /tmp/aluminos-browser-native-guest-01.
ELF 21b5f0090d22792d260ca84004d5fc6a72bd7b4adc5ae95e540f66442f462846.
Actual HTML delivery succeeds (200 / 2002 bytes / finish=0), followed by
owned-map error=Poisoned, backend line=508, native-services fatal, TEST FAIL.
The backend line is the map_owned error branch in the frozen source, not a
successful mapping or a claim that Host may continue. Full source deltas and
linked inputs remain in diagnostic-linked-input on the runner.

The next x86 reporting-only correction preserves memory::Error::Tables through
Runtime::Error::OwnedMemory. Host still poisons and rejects on any failure.
No mapping, frame, alias or stack limit changed by that diagnostic.
