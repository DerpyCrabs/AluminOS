# Native URL editor verification

Focused Spark3 checkout: `browser-chrome.2mTMEYwo`.
`chrome-red.log` rejects the absent production module; `chrome-green.log` passes
the two real controller tests; `chrome-final.log` passes all three tests,
including the real font and desktop title renderer.

Spark2 checkout: `browser-chrome.5nOhZaEZ`.
`chrome-build.log` records the genuine x86 release browser link with provisioned
archive inputs. `chrome-harness.log` and `chrome-routing.log` hold the affected
host checks. Actual guest verification remains pending.

Commands use nightly-2026-10-26 and CARGO_BUILD_JOBS=8 on Sparks only.
No synthetic test raster is guest evidence. See ADR0092 for ownership and scope.

## Preserved first guest

`run.csgV1Uip`, invocation `run-1793078080107234419-439243`, guest
`x86_64-browser-1793078102539613527-439243` reached all 108 input ACKs,
committed/rendered native 你好 and accepted the navigation call, but timed out
before final response/scanout. It remains a failure. The original wrapper log
and actual `first-chrome.png`/`first-edited.png` are preserved. Both were inspected.

The request verifier initially assumed navigation ID 2; actual Ladybird emitted
an intervening resource request. The correction binds the successful response
identity after the exact navigation event, preserving two exact authenticated
/browser server records. A regression covers intervening failed resource,
CRLF, wrong status/ID, empty body and missing navigation/Latin snapshot.

Native URL presentation now follows the existing eight-command delivery batch,
instead of repainting/uploading the full desktop after every key. Observed
Chinese/Latin markers are emitted only after real presentation. The 290-second
guest deadline and 300-second trusted clock window are unchanged.

`run.wOQ8Egn4` also timed out after all 108 ACKs. It adds actual Latin-edit
presentation proof but still has no completed second response. Its separate
wrapper log is retained unchanged. The next harness derivative captures the
post-navigation frame even while response evidence is pending, and reduces
idle delay after ordered input ACKs from 250 to 50 ms. Capture retry delay stays
250 ms; semantic barriers and final navigation/HTTPS checks are unchanged.
No weaker outcome is promoted to PASS.

The cadence derivative `run.HPulROlc` also remains a timeout failure. Its final
capture showed the old document. Observed outgoing-input timing left only a
short interval for the new navigation. ADR0092 therefore gives only the expanded
Browser scenario a fixed 440-second guest/450-second clock budget, with both
certificates required to cover [S,S+453]. Ordinary Network/Cxx retain 300 seconds.
`window.log` and `xtask/test_remote_display.py` checks verify the finite bounds,
coverage rejection and updated demo default. The original logs are unchanged.

Work redirected by the user to ARM/KVM, performance and feature gaps. The extended
450-second clock-window diagnostic `run.jRE2aija` did not pass: request 3 ended
with native TLS error 4, followed by a real C++ verification failure. This
establishes an actual repeat-navigation defect beyond the earlier short deadlines.
No URL navigation acceptance is claimed and no more x86 input matrices are queued.
