# Owned four-level descriptor subset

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
The software assertion `uniform_wb_mtrrs` must cover every mapped and table page;
WB-MTRR plus WB/UC-PAT yields WB/UC under normal caching
([Intel memory-type table 11-7](https://www.intel.com/content/dam/www/public/us/en/documents/manuals/64-ia-32-architectures-software-developer-vol-3a-part-1-manual.pdf)).
A later trusted layer must establish that assertion from actual per-range MTRR
state, validate CR3 and CPU/model state, and preserve these meanings. There is
no MTRR reader, PAT rewrite, framebuffer/WC support, TLB operation or activation.
