# Owned four-level descriptor subset

Native C/C++ images use the checked-in `x86_64-unknown-none.json` target with
the SysV SSE2 floating-point ABI. Its basename retains the architecture triple;
xtask passes the JSON path explicitly and rebuilds core/alloc/compiler-builtins
inside the invocation's isolated target directory. The upstream target's
`rustc-abi=softfloat` is incompatible with the preserved C++ archives, including
public math symbols supplied by compiler-builtins. Native startup tests the
actual linked `floorf`, `ceilf`, `powf` and `fmod` through an assembly SSE caller.
Non-native images retain their original upstream target.

BSP and AP assembly initialize CR0.EM/TS, CR4.OSFXSR, x87 and MXCSR before any
Rust instruction can use SSE. External IRQ/NMI entries remain assembly-only and
touch no FP/SIMD state. Cooperative switches preserve the SysV control state;
SSE data registers are caller-saved. AVX and interrupt-time Rust remain excluded.

`paging::Format::new(Snapshot)` checks a software report, never live registers.
Private fields freeze the selected geometry/attribute meanings. This is numeric
validation, not a capability to activate tables. The generic `TableEncoder`
contract numbers PML4 through PT as levels 0 through 3.

The implementation supports signed canonical 48-bit VAs and reported 32..52-bit
PAs. It emits supervisor, non-global, final 4 KiB leaves. The decoder rejects
huge entries, nonzero invalid entries, software/ignored bits, unsupported cache
indices, and out-of-width address bits. Parent RW/U/S restrictions accumulate
with AND, NX with OR. A is permitted at every level and D only at leaves; these
bits do not change the semantic mapping. D is accepted even with RO restrictions
as an inspection tolerance, not evidence that hardware just wrote that page.

Snapshot checks require paging/PE/WP, PAE, LME/LMA/NXE, reported NX/PAT support,
normal caching, and disable LA57, PCIDE, PGE, SMEP/SMAP, protection keys, CET and
LASS. The last two avoid shadow-stack D-bit semantics and additional linear
access restrictions. Unchecked register fields are NOT certified valid.

Primary rule reference: [Intel SDM Vol. 3A, 253668-085US, October 2024](https://cdrdv2-public.intel.com/835754/253668-sdm-vol-3a.pdf),
§§5.5 (formats), 5.6 (permissions), 5.8 (A/D), 5.9.2 (PAT selection),
13.12.3 (PAT leaf index). Child-structure fetch selects index `2*PCD+PWT` from
its parent, hence zero for emitted parents. **Root fetch instead uses CR3**
when PCIDE=0; this module does not accept or validate CR3. Final 4 KiB leaves
select `4*PAT+2*PCD+PWT` with PAT at bit 7. These are separate rules.

Normal selects immutable PAT value 6 (WB), Device selects 0 (UC), never UC-.
The software assertion `uniform_wb_mtrrs` must cover every Normal and table page;
WB-MTRR plus WB/UC-PAT yields WB/UC under normal caching
([Intel memory-type table 11-7](https://www.intel.com/content/dam/www/public/us/en/documents/manuals/64-ia-32-architectures-software-developer-vol-3a-part-1-manual.pdf)).
A later trusted layer must establish that assertion from actual per-range MTRR
state, validate CR3 and CPU/model state, and preserve these meanings. There is
no PAT rewrite in the encoder; live validation and activation belong to `transition`.


## Owned boot framebuffer

`Format::new_with_framebuffer` preserves the normal constructor and Snapshot
literals while additionally requiring PAT slot 5 = 1 (WC), distinct from Normal
and Device slots. It encodes PWT=1/PCD=0/PAT=1 (4 KiB bit 7) and decodes the
slot as `BootFramebuffer`, requiring the leaf NX bit itself. No cache controls
are rewritten. Normal mappings and every allocated/spare arena page retain the
unchanged strict WB MTRR proof.

`cache::Mtrrs::verify_framebuffer` validates the same finite complete register
model and walks every fixed/variable boundary. Fixed MTRRs take precedence below
1 MiB; variable matches resolve identical types, UC dominance, and WB+WT=WT.
Other overlaps are undefined and rejected. Supported resolved UC/WC/WT/WP/WB
all combine with PAT WC as WC: Intel SDM revision 089 volume 3A table 13-7,
[manual](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf).
UC dominance applies to MTRR resolution, not the subsequent PAT combination.
The pre-existing enabled fixed/default-WB model remains required.

`transition::Validated` borrows framebuffer coverage separately; validation,
activation preflight and post-switch capture recheck it as well as strict Normal
and arena WB coverage. Post-switch controls must exactly equal the preflight
state except CR3. `memory::takeover_display` requires the exact resource mapping
once in the bounded manifest, rejects extra framebuffer leaves/resource aliases,
and keeps actual-root whole-tree inspection. Other device leaves remain excluded.

The retained owner lends a noncloneable `BootDisplay` once via a mutable borrow.
Only authentic exclusive framebuffer ownership at unsafe takeover permits that
claim; copied numeric metadata cannot construct a writer. Presentation packs
visible pixels into aligned volatile words without reading scanout or writing
padding, then issues `SFENCE` before return. Cache controls/mappings remain stable
for the borrowed lifetime. This is completed WC-store publication, not vblank
synchronization. Existing 512-page/512-entry preflight limits are unchanged.
