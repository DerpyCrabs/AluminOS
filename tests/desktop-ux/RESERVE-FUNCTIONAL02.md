# Reviewed strict HOST: standalone reserve plan

**PLAN ONLY. No fresh-input preparation or guest release.** This supersedes
neither earlier outcomes nor frozen proposal01. The proposed workload is exactly
one reserve guest, all 11 stages, legacy idle, ARM/KVM host CPU, one vCPU, 8 GiB,
initial 1920x1080, unchanged fresh66 frontend. No eager arm, build, performance
claim, rescue, retry, or automatic second guest. Google retirement remains open.

All paths below are on Spark1 under
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
The exact reviewed HOST source `943697b758fde2e5817303120719ba2d05e2ff2a`
(integrated equivalent `86e6c858`) is frozen at **`target/rf02h`**. Its 8707-file
manifest matches the reviewed source07 and this commit's preceding source
checkpoint, without rebasing to newer coordinator main. This documentation
commit is outside that frozen execution source. No passing controls were rerun.

The metadata archive is **`target/reserve-functional-plan02/`**:

| File | SHA-256 |
| --- | --- |
| `host-source-manifest.json` | `0a86b37a4b28953c1a6eb0869951946306bd75092381e482ef6a0c92f53e2e27` |
| `plan.json` | `c2f2cbe4f62bbfbf09b40f20ab0f87664ba23bd345be6579a7641e839ecc14e8` |
| `fixture-mode-spec.json` | `2967c96fb98d605eaa595d414d5bea6958940bdf0e49f74499b2f8de8737670b` |
| `strict-admission-template.json` | `076c4ea34b57af99da135dbf7f27c524b25520117f7217ce77ceeb9911ad38ce` |
| `strict-admission-closure-spec.json` | `63623de963e797df44d4274dec3a29e61c253dfc0e5fdec7317bd27280089104` |
| `preparation-recipe.json` | `9538d271b1e285f3967aa6aef82e8ba4b4b079ec015f336fc94a6931423e673c` |
| `checkpoint-pins.json` | `03bf217f518ac3e6fd9b22f0eb4d127c14018ca387514ad1600f51367b34f683` |

The unchanged GUEST is `6780c8d7358297207717488730fa2f9b1c1d53d2`, manifest
`11601dfa05e7a19713e84498fe227effb4cef7dde471bf552dcd13010dd14516`, existing
reserve kernel `d7ff71ca73813607a7b2c1eed4238b34435393bc79dc430e9427123a2d189f95`,
candidate `contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d`,
actual linked native inputs
`2cc0149998816eda827d260b817bb92ab8edec82edd5ba6e2f8d9d298a64b685`.
The original descriptor is `target/memory06-corrected03/build-reserve/image.json`;
it and all historical data remain immutable. HOST/GUEST source equivalence is
not claimed. The prior authenticated source/native/client/runtime audit is
retained by exact hash, with fresh actual verification required before release.

## Proposed preparation, still unauthorized

After separate authorization, provision only new `target/rf02h/target/` paths:
`f` (fixture), `f-receipt.json`, `i/fat`, `i/https`, and `i/image.json`.
Use the pinned `fixture_admission.py create` command in the recipe with untouched
donor `target/memory06-stage01/fixture-reserve`, donor inputs pin `842a3b05…`
and closed frontend pin `cb3ec126…` (full pins in the recipe).

Copy by value; never hardlink, reuse executed state, or repair originals. The
spec binds 77 exact file bytes and 87 paths, UID/GID 1000, immutable directories
and backend 0500, immutable data 0400, mutable library files 0600, library/state
directories 0700. Require actual read/write/traverse access, empty fresh state,
regular/no-symlink paths, mutable link count one, and recorded inode/device
identity distinct from the donor. Actual receipt/hash remain **PENDING**.

Copy the original FAT by value without rebuilding. Run the pinned existing
`xtask/https_fixture.py prepare` into absent `i/https`, without serving it. Only
fresh `https-root.der` and `https-nonce` may replace prepared FAT members. Kernel,
resources, EFI loader, launch contract, limine configuration, initial boot-time,
and the full other member set stay exact. Authenticate CA key/certificate,
PEM/DER/FAT equality, server key/certificate, CA chain, hostname/SAN/EKU/validity,
and exact matching 32-hex nonce. Retain hashes/tool provenance without publishing
private keys. Derive image metadata by changing only the FAT path and those two
members' hashes/sizes; preserve invocation, source116, kernel/native identities.
Record the comparison in separate `i/closure.json`. All actual fresh TLS/FAT,
derived-image and closure hashes remain **PENDING**.

The strict template closes every HOST source file plus guest/native/client,
runtime, future fixture, FAT/TLS and receipt inputs. It intentionally contains
null hashes and absent future paths: **its hash is not an executable admission
hash**. After preparation, compare all known/predicted pins, fill only pending
hashes, and review the exact final `strict-admission.json` bytes/hash. No self-pin
or hash cycle is used. Run fixture mode/inode verification immediately before
any later launch; ordinary file hashes cannot substitute for it.

## Future command, not released

After preparation review and separate one-guest release only:

```sh
python3 -B target/rf02h/tests/desktop-ux/arm.py run \
  --image "$PWD/target/rf02h/target/i/image.json" \
  --backend "$PWD/target/rf02h/target/f" \
  --runtime "$PWD/target/memory05-stage01/runtime" \
  --output "$PWD/target/rf02h/target/r" \
  --strict-stop-plan "$PWD/target/rf02h/target/strict-admission.json" \
  --strict-stop-plan-sha256 PENDING_ACTUAL_REVIEWED_SEALED_ADMISSION_SHA256
```

Immediate gates include fixed ports 18444/32500, fresh empty state, actual
fixture and TLS closure, exact frozen source and all sealed hashes. Normal owned
launch alone makes fresh VARS and refreshes private boot-time. First failed
stage/helper/admission/native/product/timeout or unhandled exception means no
further physical input, remaining stages blocked, bounded existing-peer
diagnostic once before owned quit/reap, with all error classes retained. ALL11,
typed copy and move completion, guest POST/poll identity, separate HOST status,
bytes/ACK/current rendering, required retirement, and process cleanup remain
mandatory. Wrapper zero or prior copied bytes cannot qualify it.

Only immutable HOST code and plan metadata were copied/written. Future HOST
`target/` is absent. No fixture/state, certificate, FAT, service/schema, build, or
guest was created. Parent review of this checkpoint precedes preparation.
