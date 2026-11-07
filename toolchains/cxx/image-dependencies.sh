# Sourced by dependencies.sh image-deps: same native toolchain, sysroot, Spark/job guard.
[[ "$arch" != host ]] || exit 2
build_webp() {
cmake -S "$src/webp" -B "$work/build/$arch-webp" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DWEBP_BUILD_ANIM_UTILS=OFF -DWEBP_BUILD_CWEBP=OFF -DWEBP_BUILD_DWEBP=OFF -DWEBP_BUILD_GIF2WEBP=OFF -DWEBP_BUILD_IMG2WEBP=OFF -DWEBP_BUILD_VWEBP=OFF -DWEBP_BUILD_WEBPINFO=OFF -DWEBP_BUILD_EXTRAS=OFF -DWEBP_BUILD_WEBPMUX=OFF -DWEBP_BUILD_LIBWEBPMUX=ON -DWEBP_ENABLE_SIMD=ON
cmake --build "$work/build/$arch-webp" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-webp"
}
if [[ "$stage" == webp ]]; then
    build_webp
    return
fi
cmake -S "$src/brotli" -B "$work/build/$arch-brotli" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DBROTLI_BUILD_TOOLS=OFF -DBROTLI_DISABLE_TESTS=ON
cmake --build "$work/build/$arch-brotli" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-brotli"
cmake -S "$src/woff2" -B "$work/build/$arch-woff2" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DNOISY_LOGGING=OFF
cmake --build "$work/build/$arch-woff2" --target woff2common woff2dec woff2enc --parallel "$jobs"
install -m644 "$work/build/$arch-woff2/"*.a "$prefix/lib/"
cp -a "$src/woff2/include/woff2" "$prefix/include/"
install -m644 "$work/build/$arch-woff2/"*.pc "$prefix/lib/pkgconfig/"
cmake -S "$src/jpeg" -B "$work/build/$arch-jpeg" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DENABLE_SHARED=OFF -DENABLE_STATIC=ON -DWITH_SIMD=OFF -DWITH_TURBOJPEG=OFF
cmake --build "$work/build/$arch-jpeg" --target jpeg-static --parallel "$jobs"
install -m644 "$work/build/$arch-jpeg/libjpeg.a" "$prefix/lib/"
install -m644 "$src/jpeg/src/jpeglib.h" "$src/jpeg/src/jmorecfg.h" "$src/jpeg/src/jerror.h" "$work/build/$arch-jpeg/jconfig.h" "$prefix/include/"
cmake -S "$src/png" -B "$work/build/$arch-png" "${common[@]}" -DCMAKE_C_FLAGS="$target_flags" -DCMAKE_INSTALL_LIBDIR=lib -DPNG_SHARED=OFF -DPNG_STATIC=ON -DPNG_TESTS=OFF -DPNG_TOOLS=OFF -DPNG_HARDWARE_OPTIMIZATIONS=OFF -DSKIP_INSTALL_PROGRAMS=ON
cmake --build "$work/build/$arch-png" --target png_static --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-png"
build_webp
export BROWSER_TARGET_CFLAGS="$target_flags" BROWSER_TARGET_CXXFLAGS="$target_cxx_flags"
python3 "$here/meson-browser-cross.py" "$arch"
meson_setup "$work/build/$arch-dav1d" "$src/dav1d" --cross-file "$work/build/$arch-browser.ini" --wrap-mode=nodownload --prefix=/usr --libdir=lib -Denable_asm=false -Denable_tools=false -Denable_tests=false
ninja -C "$work/build/$arch-dav1d" -j "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" python3 -m mesonbuild.mesonmain install -C "$work/build/$arch-dav1d" --no-rebuild
cmake -S "$src/avif" -B "$work/build/$arch-avif" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DAVIF_CODEC_DAV1D=SYSTEM -DAVIF_LIBYUV=OFF -DAVIF_BUILD_APPS=OFF -DAVIF_BUILD_TESTS=OFF
cmake --build "$work/build/$arch-avif" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-avif"
cmake -S "$src/highway" -B "$work/build/$arch-highway" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DHWY_ENABLE_TESTS=OFF -DHWY_ENABLE_EXAMPLES=OFF -DHWY_ENABLE_CONTRIB=OFF
cmake --build "$work/build/$arch-highway" --target hwy --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-highway"
cmake -S "$src/jxl" -B "$work/build/$arch-jxl" "${common[@]}" -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_TESTING=OFF -DJPEGXL_ENABLE_TOOLS=OFF -DJPEGXL_ENABLE_JPEGLI=OFF -DJPEGXL_ENABLE_DOXYGEN=OFF -DJPEGXL_ENABLE_MANPAGES=OFF -DJPEGXL_ENABLE_BENCHMARK=OFF -DJPEGXL_ENABLE_EXAMPLES=OFF -DJPEGXL_ENABLE_JNI=OFF -DJPEGXL_ENABLE_SJPEG=OFF -DJPEGXL_ENABLE_OPENEXR=OFF -DJPEGXL_ENABLE_SKCMS=ON -DJPEGXL_ENABLE_TCMALLOC=OFF -DJPEGXL_FORCE_SYSTEM_BROTLI=ON -DJPEGXL_FORCE_SYSTEM_HWY=ON
cmake --build "$work/build/$arch-jxl" --parallel "$jobs"
DESTDIR="$ALUMINOS_SYSROOT" cmake --install "$work/build/$arch-jxl"
