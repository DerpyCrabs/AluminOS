# Bounded libc lease cache review

Independent gpt-6.1-sol large_cache_review inspected allocator policy transform,
fixed lease metadata, exact raw disposal and host ownership tests. No concrete
ownership/accounting blocker found. Review requested deterministic test coverage
for alignment incompatibility, blocked concurrent eviction/reclaim, map failure
retry and final failure; these were added without changing production code.
Latest actual-policy/frg host test passes1219maps=1219exactunmaps.

Parent checked activation lifetime (publish-once immortal fused image), GetPid
context/busy validation on cache hits, and frg explicit metadata initialization
before dirty backing reuse. Application anonymous mapping is not intercepted.
Pending disposal stays charged until raw unmap completes. No raw operation is
performed while holding cache metadata lock. Future image revocation requires
quiescence and explicit empty reclaim before ownership withdrawal.

Actual native baseline run.K0IhNuAk and candidate run.VKaVgn8o pass18sample matrix,
ordinary/aligned reuse,64MiB capacity, zero/realloc/content/cross-free checks and
empty reclaim. Candidate Google HTTPS/search/scroll passes inspected guest output.
Full benchmark acceptance and default artifact promotion remain separate.
