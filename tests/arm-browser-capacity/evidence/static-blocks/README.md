# ARM static block integrated build-only stack audit

Spark3 run.4S2d79qo builds the genuine browser-speedometer profile with the
opt-in static2MiB RAM format, current2GiB/v5 launch and inputs10. No guest is
claimed by this evidence. Exact ELF identity and disassembly-derived frames
are retained alongside this file.

Largest affected bootstrap chain: kernel_main614464 + owned_view_smoke464 +
Runtime::protect_owned176 + change_owned738608 + inspect_tree67776 + four
Walker frames272 each =1422576bytes, below2MiB by674576bytes.
Browser metadata chain: Host128 + Runtime176 + change_owned738608 +
inspect67776 +4x272 =807776bytes, below the1MiB remaining guard by240800bytes.
Worker floor2MiB and initial owner4MiB are unchanged. This remains a bounded
metadata-chain audit, not proof against arbitrary C++ recursion.

The later source-only MappingProfileClock alias selects the same GenericTimer
for this Google-derived feature and unit type for default profiles; it removes
an unnecessary default-profile timer type dependency and changes no measured
Google types or call flow. Actual guest build/source provenance is retained
separately by its invocation.
