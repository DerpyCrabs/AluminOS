#!/usr/bin/env bash
set -euo pipefail
arch=${1:?arch}
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work=${CXX_WORK:-$(realpath "$here/../../target/current-sdk")}
jobs=${CXX_JOBS:-8}
[[ "$work" = /* && "$work" != *[[:space:]]* && "$jobs" =~ ^[1-8]$ ]] || exit 2
case "$arch" in aarch64|x86_64) ;; *) exit 2;; esac
# Explicit guest ISA only; never inherit the Spark host CPU target.
export ALUMINOS_ARM_ISA=${ALUMINOS_ARM_ISA:-armv8-a}
case "$ALUMINOS_ARM_ISA" in
    armv8-a|armv8-a+lse) ;;
    *) echo 'ALUMINOS_ARM_ISA must be armv8-a or armv8-a+lse' >&2; exit 2 ;;
esac
unset CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH OBJC_INCLUDE_PATH LIBRARY_PATH CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CMAKE_PREFIX_PATH ALUMINOS_BUILD_RUNTIME
export ALUMINOS_LLVM="$work/host/usr/lib/llvm-19/bin"
export LD_LIBRARY_PATH="$work/host/usr/lib/$(uname -m)-linux-gnu" PYTHONPATH="$work/host/python"
export PATH="$work/host-browser/bin:$work/link-driver:$work/host/python/bin:$ALUMINOS_LLVM:/usr/bin:/bin"
mkdir -p "$work/logs/browser/$arch" "$work/host-browser" "$work/build"
exec > >(tee "$work/logs/browser/$arch/desktop.log") 2>&1
src="$work/native-source" prefix="$work/host-browser"
common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DCMAKE_EXPORT_COMPILE_COMMANDS=ON)
    export ALUMINOS_ARCH="$arch" ALUMINOS_SYSROOT="$work/sysroots/$arch"
    prefix="$ALUMINOS_SYSROOT/usr"
    export PKG_CONFIG_SYSROOT_DIR="$ALUMINOS_SYSROOT" PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig:$prefix/share/pkgconfig" PKG_CONFIG_PATH=
    resource=$("$ALUMINOS_LLVM/clang" -print-resource-dir)
    target_flags="--target=$arch-unknown-aluminos --sysroot=$ALUMINOS_SYSROOT -ffreestanding -fno-stack-protector -fno-pic -fno-pie -ftls-model=local-exec -D__aluminos__=1 -D_GNU_SOURCE=1 -nostdinc -isystem $prefix/include -isystem $resource/include"
    case "$arch" in
        aarch64) target_flags+=" -march=$ALUMINOS_ARM_ISA -mstrict-align -mabi=aapcs -mtp=el1 -mno-outline-atomics -mcmodel=small";;
        x86_64) target_flags+=" -mno-red-zone -mcmodel=kernel -march=x86-64";;
    esac
    case "${ALUMINOS_NORMAL_RAM:-0}" in
        0) ;;
        1) if [[ "$arch" == aarch64 ]]; then target_flags=${target_flags/-mstrict-align/-mno-strict-align}; fi ;;
        *) echo 'ALUMINOS_NORMAL_RAM must be 0 or 1' >&2; exit 2 ;;
    esac
    target_cxx_flags="-nostdinc++ -isystem $prefix/include/c++/v1 $target_flags -fno-exceptions"
    common+=(-DCMAKE_TOOLCHAIN_FILE="$here/cmake/aluminos.cmake" -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_POSITION_INDEPENDENT_CODE=OFF -DCMAKE_PREFIX_PATH="$prefix")
meson_setup() {
    local build_dir=$1
    shift
    local refresh=()
    [[ ! -f "$build_dir/meson-private/coredata.dat" ]] || refresh=(--reconfigure --clearcache)
    python3 -m mesonbuild.mesonmain setup "${refresh[@]}" "$build_dir" "$@"
}
    cmake -S "$src/zlib" -B "$work/build/$arch-zlib" "${common[@]}" -DZLIB_BUILD_EXAMPLES=OFF
    cmake --build "$work/build/$arch-zlib" --target zlibstatic --parallel "$jobs"
    # Preserve unchanged SDK inputs so downstream Ninja dependencies stay clean.
    install -C -m644 "$work/build/$arch-zlib/libz.a" "$prefix/lib/libz.a"
    install -C -m644 "$src/zlib/zlib.h" "$work/build/$arch-zlib/zconf.h" "$prefix/include/"
    install -C -m644 "$work/build/$arch-zlib/zlib.pc" "$prefix/lib/pkgconfig/"
    cmake -S "$here/../ext4/sqlite" -B "$work/build/$arch-ext4-sqlite" "${common[@]}" -DSQLITE_SOURCE="$src/sqlite"
    cmake --build "$work/build/$arch-ext4-sqlite" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-ext4-sqlite"
    cmake -S "$src/expat/expat" -B "$work/build/$arch-expat" "${common[@]}" \
        -DCMAKE_INSTALL_LIBDIR=lib -DEXPAT_SHARED_LIBS=OFF -DEXPAT_BUILD_TOOLS=OFF \
        -DEXPAT_BUILD_EXAMPLES=OFF -DEXPAT_BUILD_TESTS=OFF -DEXPAT_BUILD_DOCS=OFF
    cmake --build "$work/build/$arch-expat" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-expat"
    cmake -S "$src/freetype" -B "$work/build/$arch-freetype" "${common[@]}" \
        -DCMAKE_INSTALL_LIBDIR=lib -DFT_REQUIRE_ZLIB=ON -DFT_DISABLE_BZIP2=ON -DFT_DISABLE_PNG=ON \
        -DFT_DISABLE_BROTLI=ON -DFT_DISABLE_HARFBUZZ=ON
    cmake --build "$work/build/$arch-freetype" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-freetype"
    export SDK_TARGET_CFLAGS="$target_flags" SDK_TARGET_CXXFLAGS="$target_cxx_flags"
    python3 "$here/meson-font-cross.py" "$arch"
    meson_setup "$work/build/$arch-desktop-harfbuzz" "$src/harfbuzz" \
        --cross-file "$work/build/$arch-fonts.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib \
        -Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dintrospection=disabled \
        -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dchafa=disabled -Dicu=disabled -Dfreetype=enabled
    ninja -C "$work/build/$arch-desktop-harfbuzz" -j "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" python3 -m mesonbuild.mesonmain install -C "$work/build/$arch-desktop-harfbuzz" --no-rebuild
cmake -S "$src/webp" -B "$work/build/$arch-webp" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DWEBP_BUILD_ANIM_UTILS=OFF -DWEBP_BUILD_CWEBP=OFF -DWEBP_BUILD_DWEBP=OFF -DWEBP_BUILD_GIF2WEBP=OFF -DWEBP_BUILD_IMG2WEBP=OFF -DWEBP_BUILD_VWEBP=OFF -DWEBP_BUILD_WEBPINFO=OFF -DWEBP_BUILD_EXTRAS=OFF -DWEBP_BUILD_WEBPMUX=OFF -DWEBP_BUILD_LIBWEBPMUX=ON -DWEBP_ENABLE_SIMD=ON
cmake --build "$work/build/$arch-webp" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-webp"
cmake -S "$src/png" -B "$work/build/$arch-png" "${common[@]}" -DCMAKE_C_FLAGS="$target_flags" -DCMAKE_INSTALL_LIBDIR=lib -DPNG_SHARED=OFF -DPNG_STATIC=ON -DPNG_TESTS=OFF -DPNG_TOOLS=OFF -DPNG_HARDWARE_OPTIMIZATIONS=OFF -DSKIP_INSTALL_PROGRAMS=ON
cmake --build "$work/build/$arch-png" --target png_static --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-png"
