# CPU video presentation candidate

This is the source port authorized in GOAL.md and ADR0133. It changes the
non-Ganesh YUV presentation path, without a symbol wrapper or decoder change.
The original candidate remains intact. No default or closed desktop-media
candidate admission has changed.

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
It is **unaccepted**. Browser linking, real MP4 presentation, frame order,
audio and affected browser regression gates are still pending. Unit controls
and freezer success are not a rendered-video claim.
