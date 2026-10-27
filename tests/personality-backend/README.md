# Native personality backend checks

Production: `kernel/src/personality_backend.rs`; decision and constructor contracts:
`adr/0060-native-personality-backend.md`.

Only run the recipe on Spark2/3, in a fresh isolated copy at
`/home/crab/Projects/AluminOS-runs/personality-backend-0060/source`:

```sh
ssh spark-3 'python3 /home/crab/Projects/AluminOS-runs/personality-backend-0060/source/tests/personality-backend/verify-spark.py'
```

The seven host tests import private production helpers. They do not instantiate
fake Host/Frames authorities. A deliberate token-lifetime regression must fail.
The x86 fixture compiles the real kernel services and instantiates all 24 C
exports with the actual backend, then checks the emitted object symbols.

The fixture patches only its disposable source copy, restoring parent main,
workspace and dependency manifest afterward. Compile flags cap jobs at eight.
`--x86-only` skips already-passing host tests; `--symbols-only` resumes symbol
inspection without repeating compilation. The nightly used here emits objects
under `target/x86_64-unknown-none/debug/build/aluminos-kernel/*/out`.

Evidence records host results, x86 compilation, defined symbols, source hashes
and exact fixture. This is not an actual C++ image link, activation or guest run.
Runtime adapter sources can change concurrently; use `tested.sha256` to identify
which revision the x86 fixture actually compiled.

## Browser resource import

Run `verify-resources.py` on Spark3 in the same isolated copy. It checks four
assertion-failing resource regressions, eleven host tests, then the real x86
fixture (now including `Backend::install_resources`). `red-resource-api.log`
records the initial missing-API failure before implementation.

`resource-layout.json` records the locked browser layout: 93 objects fit the
unchanged 128-object limit. `resource-api.txt` records the additive API and source
hash. Parent supplies authenticated borrowed path/data inputs before publication
and before adopting stdio; the backend copies the bytes into an exclusive owned
read-only resource tree. Real resource-bundle loading remains parent work.

## Browser capabilities (ADR0068)

The frozen ADR0068 `verify-browser.py` extended the Spark3-only fixture. Four red
mutations reject broken dirent offsets, incorrect Pread offsets, lost relative
capability routing and writable imports; 13 restored-source tests pass. The host
C-export model wraps actual production FileStore helpers and is never a target
backend. It checks all 38 explicitly unavailable exports leave outputs untouched.
The frozen real production Backend x86 fixture defined 82 expected symbols,
including executable_path and Faccessat. browser-pending.txt preserves the eight
then-pending VM/thread/Exit imports. Current VM evidence below supersedes this
count without rewriting those historical logs. Existing resource import
API/evidence remains historical; browser-tested.sha256 and tested.sha256 identify
new tested source versions. No guest execution or final browser link is claimed.


ADR0070 VM verification is separate: verify-vm.py runs Spark3 mutation-red and
host checks; verify-vm-x86.py runs only in the isolated Spark2 personality-vm-0070
copy and retains genuine opt-in methods plus the actual Backend C exports.
capture-vm-evidence.py performs read-only source/count capture. See evidence/vm-0070
and ADR0070 for finite semantics and proof ceilings. No guest or fault probes.
