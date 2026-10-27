# Failed Linux run01: concurrent HTTPS admission

Same1CPU/2GiB guest and genuine Linux build, exact official2.0 assets,960×668/DPR1.
The visible progress screen was44/480; later read-only official counter was45.
Flight modules failed SSL handshakes, leaving the workload incomplete. No score.

The original four-worker fixture closed accepted connections when all workers
were occupied. Native networking limits active requests to four; upstream Linux
RequestServer/libcurl can initiate more. The comparison-only queued-admission
server preserves four workers,10s timeouts, certificate and authenticated asset
bytes, allowing one accept-loop waiter instead of dropping that handshake.
The next run observed successful sub-5ms queued admissions and advanced past
Flight, but subsequently failed for a separate OOM condition. Do not conflate
these failures or treat either as a completed benchmark.
