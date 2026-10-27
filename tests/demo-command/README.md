# Named demo command verification — ADR0087

The implementation shares the existing complete Browser pipeline; it does not
introduce a separate image or a weaker verdict. The remote wrapper selects
Spark2; the underlying provisioned-runner command is `cargo xtask demo`.

Focused snapshot: `spark-2:/home/crab/Projects/AluminOS-runs/demo.8TmrCF52`.
`evidence/demo-red-rust.log` records the missing normalization API;
`demo-red-wrapper.log` records the old wrapper rejecting `demo`. The green logs
record exact option equivalence, rejection of weaker images/ARM/all/invalid
options, unchanged ordinary-test defaults and mocked remote forwarding.
All checks ran remotely; no local builds/tests or ARM target execution.

Actual command: `./scripts/remote.sh demo`.
Fresh checkout: `spark-2:/home/crab/Projects/AluminOS-runs/run.FZrc1CMt`.
Invocation: `run-1793073389705858736-3791673`.
Guest: `x86_64-browser-1793073412371924166-3791673`.
The complete wrapper exits **0**. Host and architecture checks pass; the actual
release kernel builds and passes layout validation. The browser guest passes
46 physical input acknowledgments and six capture barriers, real HTTPS,
IME/clipboard, shrink/restoration and acknowledged host quit with process exit 0.
The final clock check is **283.141236839 seconds** within the unchanged 300-second
budget. Original command arguments are retained in `requested-command.json`.

Parent visually inspected the preedit, resized and final restored captures;
both final textareas contain café. PNGs are format conversions of the actual
PPMs; `identities.json` records original capture hashes, source-manifest/ELF
identities and exact changed-source agreement. Full immutable source, link inputs,
image and logs remain in the remote invocation. Retrieved logs are under
`target/remote-evidence/spark-2/run.FZrc1CMt/`.

This proves the named command reaches the existing finite x86 end-to-end path.
It does not establish the suspended ARM goal, terminal/launcher, pinyin,
application restart, independent final audit or Linux-relative performance.
No kernel or classifier logic changed; no new unsafe site was introduced.
