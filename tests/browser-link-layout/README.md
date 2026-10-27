# Browser libc++ override range

LLVM 19.1.1 `libcxx/src/include/overridable_function.h` annotates base allocation
functions with executable section `__lcxx_override`. Its ELF detector compares
function addresses against `__start___lcxx_override` and `__stop___lcxx_override`.
The frozen libc++abi `stdlib_new_delete.cpp.o` has a 234-byte AX section containing
four allocation functions. Because our script merges it into `.text`, explicit
bounds and KEEP are required; empty symbols would break override detection.

Spark-only, link-only regression:

```
python3 tests/browser-link-layout/check.py arch/x86_64/linker.ld
python3 tests/browser-link-layout/actual.py /path/to/aluminos-kernel
```

`BROWSER_LAYOUT_LD` optionally selects `rust-lld -flavor gnu`. The fixture links
with `--gc-sections --no-undefined`: its unreferenced override function must
survive inside RX, while ordinary unreferenced text must disappear. Original
script fails for missing bounds; removing only KEEP fails for a discarded
function. Both LLD 18 and pinned Rust LLD 23 pass the fixed script.

Spark2 isolated build: `/tmp/aluminos-browser-link-layout.zyDEHoJh`.
The full x86 release browser kernel linked with all 76 frozen archives, allocator
bridge and retained resources. Fresh private Cargo outputs were used. The final
build additionally includes the parent's three stack-observation changes listed
in `evidence/final-source-delta.json`. The original wiring tree and both failure
logs remain unchanged; initial success is retained separately as
`before-stack-observation.elf` and `before-stack-observation-link.log` remotely.

The unchanged production layout checker passes. All four real allocation
functions lie within RX range `[0xffffffff82f7ccf4, 0xffffffff82f7cdea)` (including
input alignment padding). No strong undefined symbols remain. Existing optional
weak hooks are `ak_assertion_handler`, `frg_log`, and `frg_panic`.

Final ELF SHA-256:
`ffe1c2832f608dc41124deb8bb7749e774406eb3b3b845d521b5b5db563b6db6`

Final build log SHA-256:
`57a7131cbff3c99886e426dd8d2d8d92d2285d718f2728d52fe9f378e6d23c80`

Frozen remote `source-manifest.json` SHA-256:
`69a9f2bb8919232e81ebdaedfcc785f9a98fe2c98c5d5bfdaabca163f0ba6689`

Evidence includes source/object provenance, complete input hashes, both preserved
failure logs, red/green fixtures, build output, actual range and layout checks.
Eight jobs maximum; no local build/test, ARM target, guest, QEMU, agent or commit.
