# Initialization diagnostic failure

Candidate osmireplacediag02, run.IqFHtl3c, enters constructor101 and
_auto_process_init; its first private mutex lock and unlock succeed. It then
aborts before key creation or initialization completion. No recursion marker
or allocation smoke appears. Missing raise/Sigaction services are downstream
of abort. Diagnostic-only candidate; no performance claim. The process exited
before affinity/stop capture. Failed evidence remains separate from corrections.
