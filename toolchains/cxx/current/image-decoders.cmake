# Native closure of the current upstream C++ image codecs. JPEG XL's Rust
# decoder requires panic unwinding; exclude it until that native contract exists.
find_package(JPEG REQUIRED)
pkg_check_modules(AVIF REQUIRED IMPORTED_TARGET libavif)
pkg_check_modules(WEBP REQUIRED IMPORTED_TARGET libwebp libwebpdecoder libwebpdemux libwebpmux)
import_rust_crate(CRATE_NAME libimagedecoders_rust FEATURES allocator FFI_HEADER RustFFI.h
    FFI_OUTPUT_DIR "${CMAKE_BINARY_DIR}/Libraries/LibImageDecoders")
set(image_formats "${LADYBIRD_SOURCE_DIR}/Libraries/LibGfx/ImageFormats")
add_library(AluminOSCurrentImageDecoders STATIC)
foreach(unit AVIFLoader BMPLoader ExifReader GIFLoader ICOLoader ImageDecoder JPEGGainMap JPEGLoader PNGLoader WebPLoader)
    target_sources(AluminOSCurrentImageDecoders PRIVATE "${image_formats}/${unit}.cpp")
endforeach()
target_compile_definitions(AluminOSCurrentImageDecoders PRIVATE ALUMINOS_NO_JPEGXL=1)
target_include_directories(AluminOSCurrentImageDecoders PRIVATE "${ALUMINOS_CURRENT_DEPS}/wuffs/release/c")
target_link_libraries(AluminOSCurrentImageDecoders PUBLIC libimagedecoders_rust LibGfx LibIPC LibFileSystem LibCrypto LibXML
    JPEG::JPEG PNG::PNG PkgConfig::AVIF PkgConfig::WEBP)
set(tiff_generated "${CMAKE_BINARY_DIR}/Libraries/LibGfx/ImageFormats")
add_custom_command(OUTPUT "${tiff_generated}/TIFFMetadata.h" "${tiff_generated}/TIFFTagHandler.cpp"
    COMMAND ${Python3_EXECUTABLE} "${LADYBIRD_SOURCE_DIR}/Libraries/LibGfx/TIFFGenerator.py" -o "${tiff_generated}"
    DEPENDS "${LADYBIRD_SOURCE_DIR}/Libraries/LibGfx/TIFFGenerator.py" VERBATIM)
target_sources(AluminOSCurrentImageDecoders PRIVATE "${tiff_generated}/TIFFMetadata.h" "${tiff_generated}/TIFFTagHandler.cpp")
