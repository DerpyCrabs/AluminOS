# Standalone reserve inputs prepared for review

The separately released [plan02 preparation](RESERVE-FUNCTIONAL02.md) completed
once on Spark1. **No guest is released or qualified.** No service, schema probe,
build, eager arm, physical input, or VM was started. Google retirement remains
open; all 11 functional stages and owned cleanup still require a future guest.
Old plan/proposal false fields and all previous inputs/outcomes remain unchanged.

Remote base: `/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
Raw preparation script, release, preflight, each command's stdout/stderr/return
receipt, maps and result are retained under
**`target/reserve-functional-preparation01/`**. The independently reviewed HOST
remains `target/rf02h`, source943 with manifest
`0a86b37a4b28953c1a6eb0869951946306bd75092381e482ef6a0c92f53e2e27`.
No rebase or executable source change was made.

| Actual artifact | SHA-256 |
| --- | --- |
| preparation `release.json` | `582f9ae845da531830e02dfcd227043046e8c8db36f3b6b48ff67de296ce7cba` |
| preparation `preflight.json` | `587fa971c917f88719c2efec991920aa616049ba9ee9eaeeb28523877a42ea4f` |
| `target/rf02h/target/f-receipt.json` | `b36a01b66f0c1e2163ef5abe672ac8debb7f92f5099e4835a9cd62cadd34ced6` |
| preparation `tls-files-manifest.json` | `a6559edd8746866773d5aa6af434da0418c487e533e67b69c8792c238d8fbe78` |
| preparation `fat-files-manifest.json` | `55fc768068ceef1aa4c72e8b4664ad2d4c805dcb2e09d639f30eb7040aac1270` |
| `target/rf02h/target/i/image.json` | `5b4fbf1b0c2e71477801621f8d647a18da84e096d84f3819baa1e95febc62c59` |
| `target/rf02h/target/i/closure.json` | `9f398e2d1b7ccc95a4de104abf21d1fea9f6a8d86e97ace1ef7e9054f3ebb411` |
| `target/rf02h/target/strict-admission.json` | `92021cd2121cfcc5cc8a93db7c0e9bb971c7e48bbd57d11e2f88a9609539fd8e` |
| preparation `result.json` | `fbd2a58fc5225d5b1516a1ffe6b3f584cc1a16d4b005cf225b80453e4b2215e7` |
| preparation `checkpoint-pins.json` | `17f35da3792f5fa522cf0441ad14ec1490ac53a1107dab703b4a0ae04ea2b5e4` |

Preflight rehashed all existing strict-template inputs, complete frozen HOST
and GUEST source, original FAT, native candidate/export closure, compiled
client ABI/provenance, runtime, tools, and untouched donor. The new by-value
fixture matches all 77 predicted file hashes and 87 path ownership/mode records;
all donor-corresponding inode identities differ. Mutable files have link count
one, declared effective access passes, and fresh state remains empty.

TLS preparation ran once without a server. Actual CA/key, leaf/key, CA chain,
SAN `aluminos.test`, serverAuth EKU, validity, PEM/DER and nonce closure passed.
The server certificate is valid **2026-11-01 03:33:43 through 2026-11-02 03:33:43
UTC**; validity must hold at future launch. No silent renewal is authorized.
The new FAT differs only in `https-root.der` (427 bytes, SHA
`c17b1e4a3b0784fd3a59aebfe8c20f68c14312640186f5aec5a5b94ec1b3ee11`)
and `https-nonce` (32 bytes, SHA
`d0d56b8bf66a3014b700b3adae3087507358fee1ec664301a210f74a107f9a1a`).
Initial boot-time is unchanged; only normal future private launch refreshes it.

Kernel remains `d7ff71ca73813607a7b2c1eed4238b34435393bc79dc430e9427123a2d189f95`,
GUEST source116 and actual native2cc/099 remain exact. All other FAT members,
resources, EFI loader, launch contract and configuration are unchanged. The
derived image changes only its FAT path and the two members' hashes/sizes.
The sealed 8895-file admission fills only the template's 14 pending hashes;
all known/predicted pins stayed exact. Its pure validation passed without
starting children. Final fixture/source verification passed; `target/r` is absent.

## Exact future argv, not executed or released

Canonical absolute argv is retained in preparation `exact-run-argv.json`, SHA
`4684497497423a54d4273c8bdd4d7bed7d1aa9417e1709586853ab1fb94b23c3`.
Equivalent command from the remote base, **only after separate one-guest review
and release plus immediate mode/inode/bytes/TLS/source/port gates**:

```sh
python3 -B target/rf02h/tests/desktop-ux/arm.py run \
  --image "$PWD/target/rf02h/target/i/image.json" \
  --backend "$PWD/target/rf02h/target/f" \
  --runtime "$PWD/target/memory05-stage01/runtime" \
  --output "$PWD/target/rf02h/target/r" \
  --strict-stop-plan "$PWD/target/rf02h/target/strict-admission.json" \
  --strict-stop-plan-sha256 92021cd2121cfcc5cc8a93db7c0e9bb971c7e48bbd57d11e2f88a9609539fd8e
```

No normal VARS copy or private boot-time update exists yet. Preparation success
does not establish any workflow, rendering, retirement, memory or performance
acceptance, and no further preparation/retry or guest follows automatically.
