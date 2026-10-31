# CPU video presentation candidate

This is the source port authorized in GOAL.md and ADR0133. It changes the
non-Ganesh YUV presentation path, without a symbol wrapper or decoder change.
The original candidate remains intact. No default or closed desktop-media
candidate admission has changed.

## Separate x86 candidate

`prepare.py --target x86_64` uses the original x86 SDK/ABI and the same pinned
ImmutableBitmap source. `x86_candidate.py` authenticates the unchanged x86
freezer inputs, changes only the single Gfx archive member, and checks every
other archive/object/resource. It never reuses the ARM candidate descriptor.
The resulting candidate remains explicitly selected and unaccepted; the scoped
x86 rendering proof below does not qualify the complete media path.

```bash
python3 -B toolchains/cxx/cpu-video/prepare.py X86_SDK NEW_COMPILE --target x86_64
python3 -B toolchains/cxx/browser-inputs.py NEW_PARENT --entry-root X86_INPUTS --bridge-object BRIDGE
python3 -B toolchains/cxx/cpu-video/x86_candidate.py package NEW_PARENT NEW_COMPILE NEW_STORE/cpuvideo-x86-02
```

Root Spark2 archive: `AluminOS-parent-cpu-video/{x86-compile01,x86-parent01,
x86-candidates/cpuvideo-x86-02,x86-freeze01}`. Object SHA23a30b2985aca5e9673d31eab79579a0825883cb49514fc9b47714ab20dd0d1e;
descriptor SHA3af58c3580281c193fd8ec82c014fc0d55ba4da42ea7b8c9b3028588e5f84022.
The initial packaging failure from missing compiler-host libraries remains in
x86-candidates/cpuvideo-x86-01; the corrected recipe sets the actual ARM-host
tool library path. No x86 guest result is claimed by compilation/freezing.

On Spark2, with the existing read-only SDK and parent bundle:

```bash
python3 -B toolchains/cxx/cpu-video/test-arm.py \
  /home/crab/Projects/AluminOS-closure15-normal01 \
  /home/crab/Projects/AluminOS-cxx-trials/osrasterinterface01 \
  /YOUR/NEW/controls
python3 -B toolchains/cxx/cpu-video/test_package.py
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu
python3 -B toolchains/cxx/cpu-video/prepare.py \
  /home/crab/Projects/AluminOS-closure15-normal01 /YOUR/NEW/compiled
python3 -B toolchains/cxx/cpu-video/package.py \
  /home/crab/Projects/AluminOS-cxx-trials/osrasterinterface01 \
  /YOUR/NEW/compiled cpuvideo01 /YOUR/NEW/packages
```

Every output directory must be new and outside its input trees. Preparation
checks the pinned source/compiler and retains its complete command. Packaging
requires the exact original descriptor and all its input hashes, preserves
archive member order/duplicate identities, and allows only one changed member.
Use the printed descriptor hash with the existing trial-inputs.py freezer and
an explicit store pointing to the new packages directory. No accepted bundle
is edited.

Initial Spark2 results are under the external archive
/home/crab/Projects/AluminOS-parent-cpu-video/: compile02, controls01,
package02 and freeze01. Source preparation compile01 and package01 failures
remain retained. ARM controls pass with the pinned Skia matrix objects;
chroma siting/order, row-stride and unorm16 mutations fail. Three archive
identity controls pass on ARM. The exact production ARM member compiles;
the package/freezer confirm75 unchanged archives, unchanged bridge/resources,
and only ImmutableBitmap.cpp.o changed inside LibGfx.

The experimental selection is
`cpuvideo01@926d6972e116df08fcd907349e66d1da536d44a4de2f6bdbf42a46f7e5bb4964`.
Rebuilding in a different output tree produces new provenance and a new
descriptor hash; that requires a reviewed explicit profile-pin update. It does
not silently become an admitted replacement for this immutable selection.
It is **unaccepted**. Browser linking and the sparse motion/colour proof below
now pass; audio waveform and affected browser regression gates remain pending.
Unit controls and freezer success alone are not a rendered-video claim.

## Explicit browser video lane

`cargo xtask run --target aarch64 --case browser-video --timeout 120` uses the
existing BrowserAudio one-CPU8GiB feature/hardware contract, normalv6 PCM object
and isolated18443 fixture. It is excluded from ALL and rejects shell/derp/idle
and other audio diagnostic overrides. Select exactly the CPU candidate above
or the original d931 negative, with their explicit trial stores. Existing
audio/default/desktop-media selection remains unchanged. The fixture is the
preserved320x180,32-frame H.264/AAC clip from prepare_video.py, now consumed by
TLS/range/identity tests; its concise catalog is xtask/fixtures/native-motion.json.
The controller physically starts genuine media and records playback/final Ended
scanouts. The case deliberately stays unverified pending independent review.

Initial matched guest01's ordinary-RGB-reference replay **fails**. Original d931 run
1793429181923349124-526946 shows no video; CPU candidate run
1793429248646123900-540669 visibly renders changing quadrants/moving square.
All8356 frozen source files are identical. Both fetch the exact clip and complete
193440 PCM frames/nonzero384075, then reach rendered Ended/acknowledged QMP quit.
However the existing independent RGB-reference oracle rejects both: the new
candidate's rendered colour error exceeds its unchanged24-level tolerance.
This initial reference result must not be promoted as a video pass. Both raw runs and their failed
cpu-video-replay.json remain in the external review/target/xtask/logs archive.
Representative actual captures and independent source comparison are also under
ignored target/parallel-arm-integration/cpu-video-review/ on the coordinator.

ARM host checks pass:45 library,19 binary and2 profile tests (three existing
ignored), real MP4 TLS/ranges/changed-input rejection, unchanged WAV/FLAC and
navigation fixtures. Setup failures (missing remote PATH) remain in host01/02;
host03 is the successful run. No source/decoder correction or oracle tolerance
change was made after these guest results.

## Pinned fallback-aware reference

The cause of the reference disagreement is now verified. Host ffprobe reports
unspecified colour metadata. The pinned original YUVData/ImmutableBitmap source
defaults to limited BT.709, Rec709 primaries and Skia's display gamma2.4;
the ordinary host RGB decode uses different defaults. The port retained that
existing GPU presentation policy. No candidate or guest code was changed.

fallback_reference.py authenticates the exact clip, host decoder tools and five
original policy sources, independently decodes YUV, then applies luma-weight
equations and the pinned transfer policy without importing production conversion
code. Its complete32-frame RGB output is hashed. replay.py reuses the existing
ordered-phase oracle and adds a stricter3-level per-channel limit. On the actual
positive01 captures, phases0/1/2/3 each match all four sampled RGB positions with
**zero** error. The original candidate still rejects with no observed phases.
Reversed real captures, a repeated static real frame and the original mismatched
reference reject. Four ARM reference/limit controls pass; removing the tighter
limit fails its regression. These are sparse colour/motion observations, not a
whole-frame or frame-rate guarantee.

With the authenticated private ARM host tools and their extracted library paths:

```bash
python3 -B toolchains/cxx/cpu-video/fallback_reference.py \
  /home/crab/Projects/AluminOS-closure15-normal01 /YOUR/PRIVATE/host-media-tools \
  xtask/fixtures/native-motion.mp4 /YOUR/NEW/reference
python3 -B toolchains/cxx/cpu-video/test_fallback_reference.py
python3 -B toolchains/cxx/cpu-video/replay.py BOOT /YOUR/NEW/reference/reference.rgb
```

External archive: parent-cpu-video/fallback-reference03, fallback-replay04.json
and actual-reference-controls02.json. Original failed ordinary-RGB and
forced-709-OETF references remain retained. The WAV-only opposite-channel
criterion also rejects both matched AAC runs; those WAV-specific checks do not
qualify compressed AAC output. The unchanged native counters are recorded
separately from the still-pending independent AAC waveform qualification.

## Actual x86 presentation pair

The original/candidate runs use identical frozen guest sources and the same
MP4. Both end with acknowledged QMP quit and exit0. The original rejects the
ordered-phase replay; the CPU candidate matches phases0/1/2/3 with zero sampled
RGB error against the authenticated fallback-aware reference. This retains the
same sparse observation limits as the ARM proof, without changing the decoder,
frame scheduling or replay tolerance.

Root Spark2 archive: `AluminOS-parent-cpu-video/x86-recipe/target/xtask/logs/`:
original `run-1793435856242065883-1769871`, candidate
`run-1793436247659870844-1843260`. `x86-matched-runs.json` authenticates source
equality; `x86-positive-replay01.json` and `x86-negative-replay01.json` retain
the independent replay results. Reproduce with `replay.py BOOT
REFERENCE/reference.rgb` above. Candidate captures199/364/522/691 provide the
four ordered phases.

Full audio/media acceptance remains false. Actual native PCM retirement
completes193920 frames with384075 nonzero samples, which is not playback proof.
Independent AAC reference comparison retains a startup extent discrepancy;
WAV-only opposite-channel criteria also do not apply to this AAC source. The
separate ordinary x86 BrowserAudio run fails its unchanged audible extent
requirement. See `tests/x86-platform/README.md` and the retained
`artifacts/x86-platform/browser-audio01/` proof rather than promoting an Ended
indicator or completion counter to a full pass.
