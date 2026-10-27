# ADR0087 — Named one-command browser demo

Status: implemented and verified on x86 (run.FZrc1CMt). Independent
review and whole-goal acceptance remain open.

The original goal names `cargo xtask demo`. The existing explicit x86 Browser
case already builds the genuine application and verifies HTTPS, IME, clipboard,
window resize/restoration, captures, clock evidence and QMP teardown. A new
separate demo implementation would risk weaker acceptance or diverging pins.

Normalize `demo` to `test --target x86_64 --case browser --timeout 290` before
side effects. Explicit x86/browser options and positive timeouts are allowed;
ARM/all or another case fail before runner/build work. The independent
300-second authenticated clock bound is unchanged. `scripts/remote.sh demo`
selects the same defaults and forwards the action to the existing Spark2 path.
Other commands retain their current defaults. Browser remains outside ALL.

Every invocation retains `requested-command.json`, distinguishing the requested
alias from the normalized pipeline. Host-check failure still makes the aggregate
fail even when diagnostic guest collection succeeds. No new success marker,
classifier, skipped test, firmware pin, kernel change or unsafe site is added.

The current x86-only instruction prevents ARM demo implementation/acceptance;
the original both-target objective is still open. A successful named command
proves this finite interaction, not terminal/launcher, pinyin, restart, performance
or whole-milestone completion.

Focused tests compare demo's resolved options with the explicit working command,
reject weaker cases and unsupported targets, and exercise the actual remote
wrapper through mocked transport. Tests run on Spark2 only. Runtime evidence is
recorded in `tests/demo-command/README.md` after the named command completes.

The complete `./scripts/remote.sh demo` command exits 0. Its underlying cargo
invocation uses `demo --target x86_64 --timeout 290 --case browser`; the focused
test proves bare `demo` resolves identically. All 46 input ACKs, six capture
barriers and final clock check (283.141236839 s) pass. Parent inspected actual
preedit/resized/restored captures. See the evidence report for source/ELF hashes.
