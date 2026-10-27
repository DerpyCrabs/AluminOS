# Native ARM Google search: visible manual verification

Spark3 KVM run.K7c6OXtr, invocation run-1793099780865537315-155603, guest
aarch64-browser-google-1793099807528482634-155603. Inputs10; candidate7 profile,
owned realPTP clock and transient table identity indexing.

Parent inspected actual QMP guest output: Google homepage/consent, real search
for aluminos, Google search field/title, then visible result links/snippets/images
for Facebook Aluminos, Wikipedia Aluminium and ShopAluminos. Physical address-bar
input navigated https://www.google.com/search?q=aluminos; Google's own script then
navigated its sei query. Dragging the guest scrollbar exposed Reject all; physical
click dismissed consent, and a second drag exposed the result list. Inputs and
QMP acknowledgements are retained. No DOM edits, host browser or network mock.

PNG files were converted from genuine QMP PPM on Spark3. Native DNS/TCP/TLS/HTTP
and certificate/name/time validation remain active. Some optional telemetry
requests fail; this is not a claim of full Google feature compatibility.

After visual verification, parent terminated this dedicated QEMU with SIGTERM.
The automated Google diagnostic classifier remains unverified by design; this
is a separately documented manual outcome, not a passing automated exit code.
Full source/build manifests, serial and QMP logs remain in the remote run and
target/remote-evidence/spark-3/run.K7c6OXtr/.
