# Shadow style propagation

A live shell palette change updates an input's host color, but the original
Document traversal skips its internal shadow tree. The input keeps its old ink
against the new background. Expanding the shadow guard alone still loses
inherited and layout-rebuild reasons at the non-element ShadowRoot.

`prepare.py` applies three exact replacements to the authenticated Document.cpp:
carry inherited/rebuild reasons through non-element nodes and admit the shadow
subtree for inherited, custom-property and rebuild updates. Existing element
recomputation, pruning, layout and repaint aggregation remain unchanged.

The regression extracts the entire production traversal and compiles it with
controlled node/style primitives. Original, guard-only and fixed versions run
independent inherited/custom/rebuild/no-op cases with nested shadow roots.
This tests the real traversal function; it is not a complete LibWeb rendering test.

Run on an ARM runner with the pinned SDK:

```sh
ALUMINOS_SHADOW_SDK=/owned/sdk python3 -B -m unittest discover \
  -s toolchains/cxx/shadow-invalidation -p test_style_walk.py -v
python3 -B toolchains/cxx/shadow-invalidation/prepare.py \
  /owned/sdk artifacts/shadow-document-new
```

The compile authenticates the original source, compile database and compiler,
keeps all original flags, and changes only source/output arguments. It retains
original/patched sources, exact commands, diff, compiler output and ELF/source
hashes under new ignored output. The SDK and archives stay unchanged. Integration
replaces only `Document.cpp.o` in an explicitly selected authenticated candidate;
the parent owns that candidate and its full archive-member verification.

Spark2 source/function controls and ARM object compilation pass. The historical
palette-only guest check did not verify readable input text; its strengthened
pixel gate fails on the original runtime. Actual readable-theme guest acceptance
requires the combined candidate and is recorded with the workspace UI results.
