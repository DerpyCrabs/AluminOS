# Actual native allocation boundary baseline

run.rPavN8DX / osallocation01, 8GiB ARM virt/KVM on Spark3. All468 samples,
four cross-thread ownership checks and PASS marker validated. Each sample is
32768 free/allocate pairs after4096 warmup pairs. Three repetitions rotate mode
order. Contents validated outside timing. The guest was manually stopped after
the matrix; this case does not claim browser acceptance.

Modes:0 exported malloc/free;1 getAllocator;2 getMemoryPool;3 cached actualpool.
Most32..4096-byte immediate-churn cells measure around25/18/14.8/10.8ns per pair
respectively. Different code layout and alignment affect individual cells; this
isolates boundary work, not an additive accounting of instruction cost. All
modes use the same native slab implementation and mapping/ownership backend.
No Linux comparison is inferred from these native mode differences alone.
