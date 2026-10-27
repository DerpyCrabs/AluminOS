# Failed Linux run02: actual2GiB OOM

Same genuine Linux binaries,1CPU/2GiB,no swap,960×668/DPR1, real HTTPS and
unchanged official2.0 assets. Corrected queued admission retained four TLS
workers and10s timeouts; all recorded queued admissions succeeded. The visible
workload advanced beyond the prior Flight failure (last retained progress112/480).

Linux globally OOM-killed WebContentPID3423 at2026-10-27 15:01:58UTC:
anon-rss1,770,996KiB, file-rss2,560KiB, shmem-rss4,996KiB, virtual3,083,736KiB.
The systemd browser unit subsequently failed oom-kill. No completed JSON/score.
Kernel/browser/QMP/server logs and before/after screenshots are retained.

Inferno `_unmounted` script errors also occur in the retained completed AluminOS
run; they are a shared engine/workload compatibility limitation, not evidence
of a new Linux-only regression. The OOM requires separate memory diagnosis.
