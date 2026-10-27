# Bounded owned-range churn investigation

Run.GoW2cLNb failed around 101/480 Speedometer steps: request 83 pages,
ARM extension preflight table/write capacity, live 2,955 / 348,192 pages /
20,534 maps. A request this size is below the 256 write-plan bound in the
ordinary path; the exact table-exhaustion attribution still requires the
parent's actual guest table-count diagnostics. These tests demonstrate a
mechanism, not that this mechanism caused that specific guest failure.

The inspected ARM `Active` uses `owned_ranges::Arena<128>`; closest x86 uses
identical source and capacity. `release` coalesces both neighbors, shrinks the
high-water tail and consumes adjoining free tails. When a new isolated hole
would require a 129th metadata entry, it returns false and safely forgets that
vacant hole. The lost range is never reused or confused with live reservations.
The allocator never later discovers forgotten adjacency. The owned unmap path
first verifies all unmaps, invalidation and whole-reservation vacancy; this
investigation changes none of those checks.

`churn.rs` directly includes both unmodified production implementations. With
512 simultaneous one-page owners, each of 32 rounds retires 256 alternate
owners, retains the tail, then reserves 256 replacements. Every allocation is
checked against all retained live spans for overlap. Both implementations give:

| Free-hole entries | Forgotten retirements | Peak reserved VA pages |
| --- | --- | --- |
| 128 | 4096 | 4608 |
| 4096 | 0 | 512 |

The 4096-entry case returns to the initial start after complete retirement.
A third test exercises 4096 simultaneous owners, 2048 isolated retirements,
exact hole reuse, adjacent merging and complete tail collapse. All three tests
passed on Spark1 using pinned nightly-2026-10-26 standalone rustc, one compiler:

```
rustc --edition=2024 --test tests/arm-owned-ranges/churn.rs -o churn-tests
./churn-tests --nocapture
```

## Bound and caveats

Assume every reservation is live or represented as a known free hole, exact
single retirement, no prior forgotten holes and valid nonoverlapping affine
owners. After tail coalescing, every maximal free hole has a distinct live
reservation immediately to its right. Therefore H <= L (free holes <= live
reservations). Reservation from a hole shrinks/removes that hole; append adds
one live reservation. Retirement joins adjacent free ranges or creates one new
hole; tail retirement removes the free suffix. These operations preserve the
partition and bound. With at most 4096 simultaneous *all-source* reservations,
4096 free entries suffice without dropping a hole, independent of lifetime
allocation count or reservation byte sizes. Guarded owners remain one contiguous
reservation; their guard pages do not add separate holes.

This is conditional on the complete owner bound, not merely a libc anonymous
ledger bound: ARM thread-stack allocations also call map_owned. Include all
other reservation producers, any in-flight reservations before ledger admission,
and permanently quarantined failed maps/dropped handles. Those count as occupied
intervals even if missing from a user-visible live-allocation count. Current
map_owned reserves before inspection/publication and deliberately quarantines
failed mappings; its fail-closed policy is unchanged. A replacement capacity
cannot recover holes already forgotten in an existing arena.

A larger ledger prevents this demonstrated avoidable VA drift, but does not
reclaim allocated hardware table pages. Variable-size first-fit fragmentation,
genuinely increasing live VA coverage, and retained empty tables can still
consume the table arena. Thus neither these tests nor H<=L prove TABLE2048 is
sufficient for the actual workload. Parent owns guest diagnostics, profile
choice and integrated stack audit. Arena free metadata uses Option<Span> (two unrestricted u64 fields, expected
24 bytes per entry on the 64-bit Rust layout). Thus a 128-to-4096 change is
expected to add 95,232 bytes to Active; actual compilation must establish
representation and frame impact.

Exact tested production snapshots, source hashes and remote output are retained
in evidence/. No production edits, guest run or table-reclaim redesign here.
