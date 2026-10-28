# Disabled-by-default libc string call counters

Run `prepare.py ORIGINAL_MLIBC OUTPUT` to pin and transform three native source
files. Rebuild those three archive members with `-I` pointing here. Preserve any
independent memcmp replacement by applying that replacement after this transform.
Compile string-profile.cpp into libc.a and native-export.cpp into the OS entry
archive. Include native-export.h in entry.cpp, call
aluminos_libc_string_profile_enable() after the start function's owner-thread
assertion, and call aluminos_libc_string_profile_sample() after each pump, before
its final return. No browser source or archive transformation is needed.

Counters are global BSS with relaxed builtin atomic accesses; no TLS or static
constructors. The disabled entry path touches only the enable flag. Known bounds
are accumulated only for memchr, strncmp and strnlen. No string is scanned by the
counter. Calls count entries (including libc-internal calls); strrchr's strlen
therefore also contributes to strlen. Totals are cumulative, across threads,
without timing or size attribution for unbounded strings. Snapshot fields are
individually atomic, not a transaction. Enabling/disabling is diagnostic gating,
not a thread rendezvous. Unsigned counters wrap modulo 2^64.

The exporter snapshots before formatting every five seconds. Its own string
calls can contribute to the next snapshot; use idle-versus-benchmark deltas to
assess this baseline. It uses clock/errno only after explicit OS entry activation,
never from primitive wrappers. This is a frequency diagnostic and can perturb
contention, so its browser score must not be used as a performance result.
