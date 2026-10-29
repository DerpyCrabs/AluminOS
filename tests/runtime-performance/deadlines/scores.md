# Final official Speedometer results — 2026-10-30

| Configuration | Retained baseline | Final runs/min | Change |
| --- | ---: | ---: | ---: |
| 1 vCPU | 31.48 | 32.23 | +2.38% |
| 4 vCPU | 30.99 | 32.32 | +4.29% |

Both final runs completed the official 10 iterations, 16 suites and 480 steps.
Cold Start Test and final screens were inspected. One physical start per guest,
no reload, one final run per configuration. No marked fixture, diagnostic entry
archive or phase tracing was used. All 78 frozen native payloads were rehashed
after each run and remained unchanged. Source identities match the workspace
implementation (`final-source.json`).

Both numerical comparisons improve. **No default artifact promotion.**
These are single runs against retained historical controls, not paired repeated
experiments or statistical proof that the idle change caused the score increase.
The retained controls used 99 Hz cycles:G profiling; these final runs did not.
That instrumentation asymmetry is disclosed. Diagnostic scores were excluded.

The browser harness retains its deliberate `unverified` classification even
after collecting a strict-schema native result. Raw `result.txt` files preserve
that verdict; completion here is supported by the original 480-step JSON and
rendered final-screen inspection, not a fabricated harness PASS. The frozen
workload still emits its previously documented Inferno/already-started messages;
480-step completion does not establish error-free application execution.

Baseline evidence: `../smp/stage6-shared-native1/evidence.json` and
`../smp/stage6-final-native4/evidence.json`. Final evidence and screenshots are in
`official1/` and `official4/`. Existing comparison caveats remain in
[the SMP comparison](../smp/comparison.md).

Same Spark3 ARM/KVM runner, QEMU SHA256, virt-8.2/GICv3, host CPU, 8 GiB and
960×668/DPR1 content viewport. vCPU pinning is 5 for one CPU and 5/6/7/8 for four;
helpers use 9. The existing Linux VM was untouched and remains paused. Host
halt-poll settings are unchanged; `host-policy-after.json` retains the final
read-only observation. No new Linux score is claimed.
