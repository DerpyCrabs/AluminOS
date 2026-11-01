# Native focus repairs

`compile.py` restores the modal dialog's previous-focus save. `removal.py` adds
identity-only, no-event focus removal and rejects detached targets while retaining
fallback semantics. It preserves the inherited shadow-style invalidation repair.
Both write outside the SDK; neither modifies existing candidates.

```sh
python3 -B compile.py SOURCE.cpp SDK ORIGINAL_DATABASE NEW_OUTPUT
python3 -B removal.py SOURCE_COPY SDK ORIGINAL_DATABASE NEW_OUTPUT
python3 -B test_recipe.py
```

The recipe tests require `DERP_MODAL_SOURCE` to name the authenticated original
HTMLDialogElement.cpp. Source-composition regressions live in
`apps/derp/tests/reopen_{modal,focus,removal}_contract.py`; use `--help` for inputs.
These controlled tests do not replace guest qualification.

`archive.py` preserves duplicate archive-member occurrences. `package.py` builds
an offline draft from the reviewed object evidence, with acceptance disabled:

```sh
python3 -B package.py PARENT EVIDENCE SDK NEW_ARTIFACTS_OUTPUT
python3 -B test_archive.py EVIDENCE PARENT SDK NEW_ARTIFACTS_OUTPUT
```

Packaging requires the reviewed parent, object receipts and pinned llvm-ar in the
evidence directory. It replaces only the four intended LibWeb occurrences,
preserves Layout Node and all other native inputs, and rebuilds the symbol index.
It does not publish a trial store/default, build an image or launch a guest.
