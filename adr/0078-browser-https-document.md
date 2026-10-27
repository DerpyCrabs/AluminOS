# ADR0078: Host-served browser verification document

Status: host fixture implemented and checked; native browser use pending.

The authenticated fixture serves `/browser` as one self-contained UTF-8 HTML
response with explicit Content-Length. It uses the invocation's nonce, contains
two empty textareas and reflects real input events into visible status/text.
No external font/script/image request is needed, so the first page exercises the
actual engine and native HTTPS service without depending on DNS or extra origins.
The prior `/aluminos` response and its exact evidence protocol remain unchanged.
Browser requests use separate `BROWSER RESPONSE` evidence; neither receipt nor
that marker proves DOM parsing, paint, native text composition or clipboard use.

The HTML layout provides deterministic, separated editor regions and colored
status panels suitable for the later QMP capture/interaction verifier. Text is
never prefilled. The system IME/clipboard must deliver real edits through the
native frontend; the document merely observes standard input events.

Spark2 real TLS tests and T3 Browser document interaction/render checks are
recorded in tests/browser-page. No QEMU run, AluminOS browser rendering or system
interaction acceptance is claimed. The temporary preview server is separate from
the nonce-bound HTTPS invocation fixture.
