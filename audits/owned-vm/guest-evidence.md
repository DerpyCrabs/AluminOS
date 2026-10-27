# First owned-view x86 guest — 2026-10-27

Focused guest result: PASS, process exit 0. This is positive execution evidence,
not guard/RO/NX fault acceptance or whole-browser acceptance.

Runner checkout: `spark-2:/home/crab/Projects/AluminOS-runs/owned-vm-guest.P0BpY4a2`.
Invocation: `target/xtask/logs/run-1793052156787533502-4045374`.
Guest: `x86_64-cxx-1793052411214512706-4095235`.
Local copy: `target/owned-vm-integration/logs/` with the same suffixes.

The checkout starts from the previously accepted Cxx invocation's immutable
source, with only the seven frozen mapping files, Host hooks, Cxx guest and
parser overlaid. Concurrent browser libc changes are excluded. Production
`xtask build --target x86_64 --case cxx` linked and passed the layout checker.
The focused host driver `target/owned-vm-integration/retained_boot.rs` calls
unchanged production `boot()` on that image, first verifying the source manifest;
it does not rebuild the guest or repeat previously passing broad host suites.
An initial host-driver compile failed on its wrapper name/timeout type; retained
`driver-compile-failure.log` precedes the corrected driver, not a guest failure.

ELF SHA256:
`046db72bbe0f69b1d45c05add81b6cad496f792ef882c8dfbc18944e60ba222c`.

Serial order:

```text
AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce=dd5ee4f9480972ac51f0473297f7b9c7
AluminOS: OWNED-VM mapped=2 protected=ro-rw unmapped=2 reclaimed=2 reused=2
AluminOS: CXX entry=0 constructors=8 tls=572 thread=2 returned=true
AluminOS: DISPLAY ready width=1024 height=768
AluminOS: TEST PASS
```

Result records screenshot verification, acknowledged host QMP quit, exit 0 and
no timeout. HTTPS fixture/clock and existing takeover checks passed. The actual
PPM was viewed after lossless PNG conversion: the existing two retained panels
remain intact; no browser content is depicted. Parser RED rejects the old
accepted Cxx log without OWNED-VM; two positive/26 negative fixtures pass.

Actual linked boot stack request is 1 MiB. Source review accounts for roughly
574 KiB of the nested mapping path; the obsolete 512 KiB total is insufficient.
The Cxx task receives a separate 1 MiB guarded owned mapping. Positive execution
does not demonstrate trapping on either guard, RO writes, NX execution or stale
VA accesses; those claims remain unmade. Mapping failure quarantine is reviewed
in source, not injected in this guest. Independent runtime acceptance is pending.

The derivative's source policy passes with the reviewed exact VM budgets. Its
first policy invocation correctly rejected the temporary host driver as an
unregistered source; the driver was moved to retained `target/retained_boot.rs`
after execution, then the source-only policy passed. Both logs are retained.
This does not certify the concurrently changing main checkout's policy state.
