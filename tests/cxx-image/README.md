# Original ELF startup boundary

See [ADR0061](../../adr/0061-cxx-image-startup.md) for the source contract,
parent integration API and exact unsafe budgets.

`verify-spark.py` must run in an isolated Spark2/3 copy under
`AluminOS-runs/cxx-image-*/source`, with `CXX_IMAGE_ELF` pointing to the genuine
native-final ELF. It authenticates its hash against saved cxx-layout evidence.
Use at most `-j8`. It first runs numeric tests against the real ELF (and explicit
malformed-file mutations), including owned-template lifetime and callback checks.
Behavioral negative controls remove admission checks and must fail tests.
A temporary kernel-main fixture then compiles the real modules and exported
resolver/accessor boundary to an x86 object; it is never executed. Source is
restored after every mutation and after the compile fixture.

No fake Frames/Active/Host, original-file execution, resolver replacement,
VM launch or guest acceptance. The only original-file numeric Image in tests
is explicitly not ownership authority and is never passed to an unsafe method.
