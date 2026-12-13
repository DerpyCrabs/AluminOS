#!/usr/bin/env bash
# Shared native dependency builds. The browser engine is built by current/.
set -euo pipefail
stage=${1:?stage} arch=${2:-host}
case "$stage" in
    libpsl|ffmpeg|image-deps|webp|sdl|gperf-host|font-deps|gn-host|skia-core|skia-fonts|web-deps|cxx-localization|simple-deps|openssl|icu|icu-host|host-deps) ;;
    *) echo "Unknown dependency stage: $stage; browser builds use toolchains/cxx/current" >&2; exit 2;;
esac
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work=${CXX_WORK:-$(realpath "$here/../../target/current-sdk")}
jobs=${CXX_JOBS:-8}
[[ "$work" = /* && "$work" != *[[:space:]]* && "$jobs" =~ ^[1-8]$ ]] || exit 2
case "$arch" in host|aarch64|x86_64) ;; *) exit 2;; esac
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
exec > >(tee "$work/logs/browser/$arch/$stage.log") 2>&1
src="$work/native-source" prefix="$work/host-browser"
common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DCMAKE_EXPORT_COMPILE_COMMANDS=ON)
if [[ "$arch" == host ]]; then
    unset PKG_CONFIG_SYSROOT_DIR PKG_CONFIG_LIBDIR PKG_CONFIG_PATH
    host_gcc_flags=()
    if host_libstdcpp=$(g++ -print-file-name=libstdc++.so 2>/dev/null) && [[ -f "$host_libstdcpp" ]]; then
        host_gcc_flags=(--gcc-install-dir="$(dirname "$host_libstdcpp")")
    fi
    host_cxx="$ALUMINOS_LLVM/clang++${host_gcc_flags:+ ${host_gcc_flags[*]}}"
    common+=(-DCMAKE_C_COMPILER="$ALUMINOS_LLVM/clang" -DCMAKE_CXX_COMPILER="$ALUMINOS_LLVM/clang++" -DCMAKE_INSTALL_PREFIX="$prefix")
    if ((${#host_gcc_flags[@]})); then
        common+=(-DCMAKE_CXX_FLAGS="${host_gcc_flags[*]}" -DCMAKE_EXE_LINKER_FLAGS="${host_gcc_flags[*]}")
    fi
else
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
fi
meson_setup() {
    local build_dir=$1
    shift
    local refresh=()
    [[ ! -f "$build_dir/meson-private/coredata.dat" ]] || refresh=(--reconfigure --clearcache)
    python3 -m mesonbuild.mesonmain setup "${refresh[@]}" "$build_dir" "$@"
}
case "$stage" in
libpsl)
    [[ "$arch" != host ]] || exit 2
    export BROWSER_TARGET_CFLAGS="$target_flags" BROWSER_TARGET_CXXFLAGS="$target_cxx_flags"
    python3 "$here/meson-browser-cross.py" "$arch"
    meson_setup "$work/build/$arch-libpsl" "$src/libpsl" \
        --cross-file "$work/build/$arch-browser.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib \
        -Ddefault_library=static -Druntime=libicu -Dtests=false -Ddocs=false
    # Only the library belongs in the SDK; the upstream CLI needs a process runtime.
    ninja -C "$work/build/$arch-libpsl" -j "$jobs" src/libpsl.a
    install -C -Dm644 "$work/build/$arch-libpsl/src/libpsl.a" "$prefix/lib/libpsl.a"
    install -C -Dm644 "$work/build/$arch-libpsl/include/libpsl.h" "$prefix/include/libpsl.h"
    install -C -Dm644 "$work/build/$arch-libpsl/meson-private/libpsl.pc" "$prefix/lib/pkgconfig/libpsl.pc"
    install -C -Dm644 "$src/libpsl/COPYING" "$prefix/share/licenses/libpsl/COPYING"
    install -C -Dm644 "$src/libpsl/list/public_suffix_list.dat" "$prefix/share/licenses/libpsl/public_suffix_list.dat"
    ;;
ffmpeg)
    source "$here/ffmpeg-native.sh"
    ;;
image-deps|webp)
    source "$here/image-dependencies.sh"
    ;;
sdl)
    [[ "$arch" != host ]] || exit 2
    cmake -S "$src/sdl" -B "$work/build/$arch-sdl" "${common[@]}" \
        -DCMAKE_INSTALL_LIBDIR=lib -DSDL_SHARED=OFF -DSDL_STATIC=ON -DSDL_TESTS=OFF -DSDL_TEST_LIBRARY=OFF \
        -DSDL_EXAMPLES=OFF -DSDL_X11=OFF -DSDL_WAYLAND=OFF -DSDL_KMSDRM=OFF -DSDL_AUDIO=OFF \
        -DSDL_VIDEO=OFF -DSDL_RENDER=OFF -DSDL_CAMERA=OFF -DSDL_SENSOR=OFF -DSDL_HAPTIC=OFF \
        -DSDL_OPENGL=OFF -DSDL_OPENGLES=OFF -DSDL_VULKAN=OFF -DSDL_UNIX_CONSOLE_BUILD=ON
    cmake --build "$work/build/$arch-sdl" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-sdl"
    ;;
gperf-host)
    [[ "$arch" == host ]] || exit 2
    mkdir -p "$work/build/host-gperf"
    cd "$work/build/host-gperf"
    CC="$ALUMINOS_LLVM/clang" CXX="$host_cxx" CXXFLAGS="-O2 -std=c++11" "$src/gperf/configure" --prefix="$prefix"
    make -j "$jobs"
    make install
    ;;
font-deps)
    [[ "$arch" != host ]] || exit 2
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
    export BROWSER_TARGET_CFLAGS="$target_flags" BROWSER_TARGET_CXXFLAGS="$target_cxx_flags"
    python3 "$here/meson-browser-cross.py" "$arch"
    meson_setup "$work/build/$arch-harfbuzz" "$src/harfbuzz" \
        --cross-file "$work/build/$arch-browser.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib \
        -Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dintrospection=disabled \
        -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dchafa=disabled -Dicu=enabled -Dfreetype=enabled
    ninja -C "$work/build/$arch-harfbuzz" -j "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" python3 -m mesonbuild.mesonmain install -C "$work/build/$arch-harfbuzz" --no-rebuild
    meson_setup "$work/build/$arch-fontconfig" "$src/fontconfig" \
        --cross-file "$work/build/$arch-browser.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib --sysconfdir=/etc \
        -Ddoc=disabled -Dnls=disabled -Dtests=disabled -Dtools=disabled -Dcache-build=disabled \
        -Ddefault-fonts-dirs=/res/fonts -Dadditional-fonts-dirs=[] -Dcache-dir=/var/cache/fontconfig
    ninja -C "$work/build/$arch-fontconfig" -j "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" python3 -m mesonbuild.mesonmain install -C "$work/build/$arch-fontconfig" --no-rebuild
    ;;
gn-host)
    [[ "$arch" == host ]] || exit 2
    cd "$src/gn"
    CC="$ALUMINOS_LLVM/clang" CXX="$ALUMINOS_LLVM/clang++" AR="$ALUMINOS_LLVM/llvm-ar" \
        CXXFLAGS="${host_gcc_flags[*]}" LDFLAGS="${host_gcc_flags[*]}" \
        python3 build/gen.py --no-last-commit-position --out-path="$work/build/host-gn"
    ninja -C "$work/build/host-gn" -j "$jobs" gn
    install -m755 "$work/build/host-gn/gn" "$work/host-browser/bin/gn"
    ;;
skia-core|skia-fonts)
    [[ "$arch" != host ]] || exit 2
    export BROWSER_TARGET_CFLAGS="$target_flags" BROWSER_TARGET_CXXFLAGS="$target_cxx_flags"
    mode=${stage#skia-}
    python3 "$here/skia-args.py" "$arch" "$mode"
    cd "$src/skia"
    "$work/host-browser/bin/gn" gen "$work/build/$arch-skia-$mode"
    targets=(skia)
    [[ "$mode" != fonts ]] || targets+=(skshaper skunicode)
    ninja -C "$work/build/$arch-skia-$mode" -j "$jobs" "${targets[@]}"
    install -m644 "$work/build/$arch-skia-$mode/libskia.a" "$prefix/lib/aluminos/libskia-raster-$mode.a"
    if [[ "$mode" == fonts ]]; then
        install -m644 "$work/build/$arch-skia-fonts/libskshaper.a" "$work/build/$arch-skia-fonts/libskunicode_core.a" \
            "$work/build/$arch-skia-fonts/libskunicode_icu.a" "$prefix/lib/aluminos/"
        python3 "$here/install-skia.py" "$arch"
    fi
    ;;
web-deps)
    [[ "$arch" != host ]] || exit 2
    cmake -S "$src/zlib" -B "$work/build/$arch-zlib" "${common[@]}" -DZLIB_BUILD_EXAMPLES=OFF
    cmake --build "$work/build/$arch-zlib" --target zlibstatic --parallel "$jobs"
    # Preserve unchanged SDK inputs so downstream Ninja dependencies stay clean.
    install -C -m644 "$work/build/$arch-zlib/libz.a" "$prefix/lib/libz.a"
    install -C -m644 "$src/zlib/zlib.h" "$work/build/$arch-zlib/zconf.h" "$prefix/include/"
    install -C -m644 "$work/build/$arch-zlib/zlib.pc" "$prefix/lib/pkgconfig/"
    cmake -S "$src/libxml2" -B "$work/build/$arch-libxml2" "${common[@]}" \
        -DCMAKE_INSTALL_LIBDIR=lib -DLIBXML2_WITH_PROGRAMS=OFF -DLIBXML2_WITH_TESTS=OFF \
        -DLIBXML2_WITH_PYTHON=OFF -DLIBXML2_WITH_LZMA=OFF -DLIBXML2_WITH_ICONV=OFF -DLIBXML2_WITH_ICU=ON
    cmake --build "$work/build/$arch-libxml2" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-libxml2"
    cmake -S "$here/sqlite" -B "$work/build/$arch-sqlite" "${common[@]}" -DSQLITE_SOURCE="$src/sqlite"
    cmake --build "$work/build/$arch-sqlite" --parallel "$jobs"
    DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-sqlite"
    ;;
cxx-localization)
    [[ "$arch" != host ]] || exit 2
    CXX_LOCALIZATION=ON bash "$here/native.sh" runtimes "$arch"
    ;;
simple-deps)
    [[ "$arch" != host ]] || exit 2
    for dep in simdjson libtommath; do
        cmake -S "$src/$dep" -B "$work/build/$arch-$dep" "${common[@]}" \
            -DCMAKE_INSTALL_LIBDIR=lib -DSIMDJSON_DEVELOPER_MODE=OFF -DBUILD_TESTING=OFF -DENABLE_CCACHE=OFF
        cmake --build "$work/build/$arch-$dep" --parallel "$jobs"
        DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-$dep"
    done
    ;;
openssl)
    [[ "$arch" != host ]] || exit 2
    mkdir -p "$work/build/$arch-openssl"
    cd "$work/build/$arch-openssl"
    CC="$ALUMINOS_LLVM/clang $target_flags" AR="$ALUMINOS_LLVM/llvm-ar" RANLIB="$ALUMINOS_LLVM/llvm-ranlib" \
        python3 "$here/openssl-configure.py" "$src/openssl" "$here/openssl-aluminos.conf" aluminos64 \
        --prefix=/usr --libdir=lib --openssldir=/etc/ssl no-shared no-dso no-module no-tests no-apps \
        no-asm no-afalgeng no-async --with-rand-seed=getrandom
    make -j "$jobs" build_libs
    make DESTDIR="$ALUMINOS_SYSROOT" install_dev
    ;;
icu)
    [[ "$arch" != host ]] || exit 2
    mkdir -p "$work/build/$arch-icu"
    cd "$work/build/$arch-icu"
    python3 "$here/icu-capabilities.py" "$arch"
    CC="$ALUMINOS_LLVM/clang $target_flags" CXX="$ALUMINOS_LLVM/clang++ $target_cxx_flags" AR="$ALUMINOS_LLVM/llvm-ar" RANLIB="$ALUMINOS_LLVM/llvm-ranlib" \
    CFLAGS="-O2" CXXFLAGS="-O2" LDFLAGS="-fuse-ld=lld -nostdlib -static -Wl,-e,main" \
    "$src/icu/source/configure" --cache-file=libc-capabilities.cache --host="$arch-unknown-aluminos" --build="$(uname -m)-unknown-linux-gnu" \
        --prefix=/usr --with-cross-build="$work/build/host-icu" --disable-shared --enable-static \
        --disable-tests --disable-samples --disable-tools --disable-extras --disable-icuio --with-data-packaging=static
    make -j "$jobs"
    make DESTDIR="$ALUMINOS_SYSROOT" install
    ;;
icu-host)
    [[ "$arch" == host ]] || exit 2
    mkdir -p "$work/build/host-icu"
    cd "$work/build/host-icu"
    CC="$ALUMINOS_LLVM/clang" CXX="$host_cxx" "$src/icu/source/configure" \
        --prefix="$prefix" --disable-shared --enable-static --disable-tests --disable-samples --with-data-packaging=static
    make -j "$jobs"
    make install
    ;;
host-deps)
    [[ "$arch" == host ]] || exit 2
    for dep in simdutf fastfloat; do
        cmake -S "$src/$dep" -B "$work/build/host-browser-$dep" "${common[@]}" \
            -DSIMDUTF_TESTS=OFF -DSIMDUTF_TOOLS=OFF -DSIMDUTF_BENCHMARKS=OFF -DSIMDUTF_ICONV=OFF -DFASTFLOAT_TEST=OFF
        cmake --build "$work/build/host-browser-$dep" --parallel "$jobs"
        cmake --install "$work/build/host-browser-$dep"
    done
    ;;
*) echo "Unknown stage: $stage" >&2; exit 2;;
esac
