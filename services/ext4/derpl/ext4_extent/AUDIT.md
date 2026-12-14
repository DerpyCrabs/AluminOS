# Ext4 allocation and extent audit

Reviewed the Rust owner and its C codecs at AluminOS revision `8fa4ad95`. The two findings below are reproduced at the Rust decision points. The pinned Linux preparation directory `target/ext4-port` was absent. These probes exercised extracted source with synthetic state and fault injection. They did not mount a volume or demonstrate durable corruption.

## Partial truncate can free a still-referenced block

[Session truncate](../../src/session.rs#L347) enables partial operations. [Full preparation](../../src/truncate.rs#L327) sorts all data and metadata allocations, rejects physical overlap and compares the total with inode sectors. At [the 64-node limit](../../src/truncate.rs#L309), the owner can [switch to the rightmost path](../../src/truncate.rs#L148) before that check, clearing the allocation list. The [leaf helper](../../../../toolchains/ext4/extent_entry.c#L233) checks physical aliases only within one leaf. [Partial preparation](../../src/truncate.rs#L184) checks the released runs against one another, staged pages and current branch **node addresses**. It never checks them against data in a retained sibling. [ReservedRanges](../../src/layout.rs#L84) covers reserved zones and the journal.

This requires inconsistent input. Consider two logically disjoint leaves pointing at block 900 on a tree large enough to trigger partial mode. The right leaf occupies block 700. Shrink to a nonzero size retaining the left mapping and dropping the right leaf. The host probe fed the same duplicate to the full allocation check and simulated the partial path after pruning. The full check returned `Corrupt`. The partial check accepted releases of 700 and 900, set `released = 2` and advanced to [stage 4](../../src/truncate.rs#L416). A set bitmap bit for 900 is sufficient for the normal free operation if counts and checksums agree. It cannot distinguish two owners. The retained mapping could therefore outlive its allocation.

Before retiring a partial batch, verify disjointness against **all** retained mappings and tree nodes, for example by streaming the retained tree against the sorted release intervals. Fail before any bitmap edit if ownership cannot be established. Add a multi-leaf alias regression above the node budget and check that all original bitmap bits survive rejection. The DerpL tree checks every pair within its bounded working set.

## Extent read can lose a submitted request on allocation failure

[Reading::step](../../src/file.rs#L305) issues each read before reserving space for its completion record. On allocation failure the first iteration returns `Io(Resources)`. A later iteration exits the issue loop and returns `Ok(None)`. Both leave the last accepted request untracked. [Completion handling](../../src/file.rs#L216) requires a matching pipeline slot and can then report `Corrupt` on a valid completion.

The probe used three contiguous blocks at physical 100, a one-block transfer limit, queue depth three and a device accepting every submission. Failure on the first reservation left one submission and zero tracked entries. Failure on the second left two submissions and one entry. Reserve capacity before submission. Test both failures and complete the accepted requests out of order.

## Allocation, lookup and rollback checks

* [Kernel writes and truncate](../../../../kernel/src/ext4_native.rs#L3212) cap file size at `u32::MAX * 4096`. Regular disk-backed truncate drains writeback before dispatch. [Read lookup](../../src/file.rs#L264) checks each node against the inherited exclusive limit and returns zeroes for holes and unwritten extents. [Append](../../src/append.rs#L451) also clips hole allocation to the next mapping and sibling boundary. The owner decodes 32768 as initialized and larger encoded lengths as unwritten.
* [Create](../../src/create.rs#L204) stages inode bitmap initialization and claim, then [reuses staged descriptor pages](../../src/create.rs#L298) for subsequent directory, child and tree allocations. [Inode claim](../../../../toolchains/ext4/inode_entry.c#L885) and [release](../../../../toolchains/ext4/inode_entry.c#L418) check bitmap state, update group and superblock counts, and regenerate checksums. Release requires a retired, empty inode. [Block changes](../../../../toolchains/ext4/inode_entry.c#L299) recount bits, check padding, require the entire range in the opposite state and check both count bounds before copying out. Stage 4 splits cross-group frees at the group boundary. These local checks preserve an initially correct aggregate. They do not establish that the initial superblock count equals the sum over all groups.
* [Insertion and merging](../../../../toolchains/ext4/extent_entry.c#L305) use a private copy and [imported Linux leaf logic](../../../../toolchains/ext4/prepare_extents.py#L29). [Split planning](../../src/append.rs#L757) reserves a leaf, full ancestors and possible root growth, rejecting growth past depth five. [Split execution](../../src/append.rs#L772) rekeys ancestors and accounts for metadata only after staging. [Cross-group allocation](../../src/append.rs#L1340) reads the transaction overlay and invalidates the descriptor cache after a metadata allocation.
* [Append rollback](../../src/append.rs#L1012) returns only the device and ranges on recoverable preparation errors. [Create](../../src/create.rs#L155) also gates recovery on an idle transport. Staged metadata becomes eligible for commit after preparation. Ordered writes can already have reached the device on later failures. The preparation rollback argument does not apply to a failed journal commit or an earlier durable partial truncate. I found no independent double free, length wrap, lost descriptor update or persisted orphan from a failed split in these paths.

## Probe artifacts

From the repository root, use the retained ignored artifacts to rebuild the decision-point probes. The script extracts the current full preflight prefix, unchanged partial finisher and read issue loop. The synthetic inode has ample sectors. The pipeline uses a deterministic reservation failure in place of memory exhaustion.

```bash
V="$PWD/target/derpl-verify/ext4_extent"
export TMPDIR="$V"
python3 -B "$V/probe.py" "$PWD"
rustc --edition 2024 -A dead_code "$V/probe.rs" -o "$V/probe"
"$V/probe" | tee "$V/probe.log"
```
