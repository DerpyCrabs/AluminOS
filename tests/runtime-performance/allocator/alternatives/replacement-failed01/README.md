# Public allocator startup failure

Candidate osmireplace01, run.oHzsrIaZ, fails in image constructors before
browser entry or allocator smoke. Missing raise/Sigaction services are downstream
of abort; this evidence does not identify the original caller. No allocator or
performance acceptance. The process exited before affinity/stop capture.
