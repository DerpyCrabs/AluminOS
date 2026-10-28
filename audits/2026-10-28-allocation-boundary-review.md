# Bounded allocation boundary review

Independent gpt-6.1-sol agent allocation_boundary_review inspected pinned
mlibc source, source-specific lazy-getter and cold-debug transformations.
No source-level blockers found. No builds/tests were performed by reviewer.

The three source-private storage instances preserve object layout, acquisition,
release publication, locked relaxed recheck, mutable const access, TLS identity,
slab-domain ownership, startup guard and absence of object destruction. Source
references occur only in defining translation units within inspected mlibc
options/sysdeps. Getter signatures remain unchanged. Same-object recursive
initialization retains the original nonrecursive-lock behavior.

Cold debug helpers preserve allocation/config/log ordering and capture free's
caller return address in free itself. No allocation authority, ownership bypass
or new unsafe boundary is introduced. No Ladybird archive changes are involved.

Parent inspected candidate object instructions: malloc/free common frames are
32 bytes versus640/656. Getter publication still uses LDAR and the original
manual_box initialized assertion. Native startup, symbol/linkage and debug/API
checks remain separate runtime acceptance requirements. Host source-derived
checks are retained under toolchains/cxx/libc-allocation/.
