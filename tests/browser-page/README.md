# Host browser document fixture

Run `python3 tests/browser-page/test_fixture.py` only on a Spark runner with port
8443 free. It creates an invocation CA, verifies a genuine TLS connection/name,
and requests `/browser` and the preserved `/aluminos` endpoint. The browser page
has two empty editors, a visible invocation nonce and actual JavaScript input
listeners. It does not prefill or synthesize IME/clipboard success.

Saved evidence: initial `/browser` 400 failure, subsequent authenticated page
success, and an escaping regression that caught an invalid JavaScript string
before correction. `script-red.log` records an unavailable optional Node check;
no Node installation or passing syntax claim was fabricated.

The final document was served by an owned temporary Python process on Spark2,
forwarded through SSH, and exercised using T3 Browser. Typing `café` into each
editor produced both visible echo values and the matching-text status, with no
console errors. The rendered result is `evidence/host-preview.png`. This preview
used a fixed diagnostic nonce and HTTP; the separate automated test proves TLS.
The preview is **not AluminOS/Ladybird, system IME, or clipboard acceptance**.
Actual QEMU input and rendered-page checks remain required.
