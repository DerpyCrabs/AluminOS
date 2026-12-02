# Explicit integrated ARM desktop/media profile

Case: `browser-desktop-media`; feature: `test-browser-desktop-media`.
This composes the existing shell, typed Derp backend and normal native PCM path
in one process/address space/privilege level. The engine owner retains the one
State/Desktop/Registry. Only the bound native audio callback worker owns PCM.
No foreign callback, yield or device wait crosses a State borrow/IRQ mask.

Hardware is fixed at one KVM CPU and8192MiB, with the existing GPU, two input
functions, NIC and sound. The v5 contract and board/runtime use
`10.0.2.2:18444`; the initial document is explicitly
`https://aluminos.test/desktop`. The distinct TLS fixture proxies only an explicit
`http://127.0.0.1:31983` origin. The ordinary Audio fixture stays on18443 and
continues clearing the proxy environment. BrowserGpu and default/demo selection
are unchanged; the parent owns the final user-facing command/wrapper.

Required explicit environment (absolute paths):

```
ALUMINOS_ARM_BROWSER_CANDIDATE=osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c
ALUMINOS_ARM_TRIAL_STORE=.../target/cxx-trials
ALUMINOS_DERP_ORIGIN=http://127.0.0.1:31983
ALUMINOS_SHELL_COMPILE_COMMANDS=.../target/audio-cxx/compile_commands.json
ALUMINOS_SHELL_ASSETS=.../target/desktop-media-assets
ALUMINOS_AUDIO_PLATFORM=.../target/audio-cxx/NativePlaybackStream-v6.o@a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113
ALUMINOS_AUDIO_QEMU=.../target/audio-qemu-network/build/qemu-system-aarch64
ALUMINOS_AUDIO_SLIRP=.../target/audio-lib/libslirp.so.0.4.0
```

Use the pinned nightly/Cargo cache and `CARGO_BUILD_JOBS=2` on Spark1. Diagnostic
controls, negative audio, root URL and measurement overrides are rejected. The
case fixes8GiB; an explicit audio memory override must also say8192. Shell is
included by the case without needing the legacy ALUMINOS_SHELL toggle.

The case freezes supplied built shell assets and remaps only paths in the one
accepted ARM compile row. It authenticates the original compile database and
compiler, and records the remapping/asset hashes. An allocated copied header
cache beside the original database is used when present; otherwise the original
explicit closure paths must exist and authenticate. It never rewrites an engine
archive. All original77 closure inputs and separately frozen resources keep
their existing descriptor/hash/order checks. The normalv6 object, private37194b
QEMU and8323b74 libslirp pins stay unchanged; diagnostic objects are refused.
Both native shell and app modules are compiled from the frozen source snapshot.

```
cargo xtask build --target aarch64 --case browser-desktop-media
cargo xtask run --target aarch64 --case browser-desktop-media --timeout 120
```

The physical capture/control lane uses `desktop-media-input.jsonl`, bounded QMP
input event arrays, actual `browser-google-*.ppm` scanouts and an owned
`desktop-media-stop` request followed by fresh capture/acknowledged quit.
Startup, module fetches, factory admission and screenshots alone grant no media
acceptance. The final combined media/video/close/reopen oracle remains required.

## Current checkpoint evidence

ARM closed-launch/admission regressions first fail without the case, then pass:
fixed oneCPU8GiB, exact contract/endpoints, original BrowserGpu sound rejection,
wrong memory/CPU, missing explicit inputs, diagnostic object/override and wrong
origin rejection. Input freezing tests use the real accepted ARM cache, preserve
source files, and reject a changed database, missing assets and symlink roots.
The explicit real TLS probe passes18444->owned31983 despite an unrelated dead
proxy environment. Existing Audio isolation is checked separately.

Cold ARM image build passes in36.30s, including both native module sets and
layout verification. Frozen source/build:
`target/xtask/logs/run-1793406905843185643-120702/` in the dedicated Spark1 tree.
Local red/green/build/probe logs remain under ignored
`artifacts/platform/desktop-media-*`. This checkpoint is build/transport/profile
evidence; actual combined guest/media/video/lifecycle acceptance stays open.

Parent review accepts the closed launch/input composition, with no new guest
unsafe sites or engine archive changes. Independent ARM checks pass three
selection/contract regressions, eighteen existing launch checks, real accepted
compiler/assets freezing, the explicit18444 TLS proxy despite a dead ambient
origin, and standalone Audio isolation. The new case remains explicitly
unverified in the guest verdict; it cannot pass from startup or image build.
Parent results stay under ignored
target/parallel-arm-integration/desktop-media-profile-review/.

The remote wrapper admits this explicit ARM case and forwards the required
runner-local inputs. With those environment paths already set for the chosen
runner, use `./scripts/remote.sh run --target aarch64 --runner spark-3
--case browser-desktop-media --timeout 120`. It does not provision the compiler,
backend or assets. The default/demo route is unchanged pending full qualification.
