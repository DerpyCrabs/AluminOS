// SPDX-License-Identifier: MIT
#include <AK/ByteBuffer.h>
#include <AK/ScopeGuard.h>
#include <LibCore/AnonymousBuffer.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <LibURL/Parser.h>
#include <LibURL/PublicSuffixData.h>
#include <png.h>

uint32_t current_graphics_probe()
{
    auto empty = Core::AnonymousBuffer::create_with_size(0);
    if (empty.is_error() || !empty.value().is_valid() || empty.value().data<void>() != nullptr) return 18;
    if (empty.value().snapshot().is_error()) return 19;
    auto storage = Core::AnonymousBuffer::create_with_size(65);
    if (storage.is_error() || storage.value().validate_backing_size().is_error()) return 20;
    for (auto byte : storage.value().bytes()) if (byte) return 21;
    storage.value().data<u8>()[17] = 42;
    auto snapshot = storage.value().snapshot(16, 2);
    if (snapshot.is_error() || snapshot.value().bytes()[0] || snapshot.value().bytes()[1] != 42) return 22;
    storage.value().data<u8>()[17] = 9;
    if (snapshot.value().bytes()[1] != 42 || !storage.value().snapshot(64, 2).is_error()) return 23;
    if (!Core::AnonymousBuffer::create_with_size(static_cast<size_t>(-1)).is_error()) return 24;
    auto url = URL::Parser::basic_parse("https://bücher.example:443/a/../b?q=1"sv);
    if (!url.has_value() || url->serialized_host() != "xn--bcher-kva.example"sv || url->serialize_path() != "/b"sv)
        return 10;
    auto site = URL::PublicSuffixData::find_matching_registrable_domain("www.example.co.uk"sv, URL::PublicSuffixData::IncludeStarRule::Yes);
    if (!site.has_value() || *site != "example.co.uk"sv)
        return 11;
    auto bitmap_result = Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, {2, 2});
    if (bitmap_result.is_error()) return 12;
    auto bitmap = bitmap_result.release_value();
    bitmap->set_pixel(0, 0, Gfx::Color::Red);
    bitmap->set_pixel(1, 0, Gfx::Color::Green);
    bitmap->set_pixel(0, 1, Gfx::Color::Blue);
    bitmap->set_pixel(1, 1, Gfx::Color::White);
    auto encoded = Gfx::PNGWriter::encode(*bitmap);
    if (encoded.is_error()) return 13;
    // Independently decode the produced PNG with libpng and compare all pixels.
    png_image image {};
    image.version = PNG_IMAGE_VERSION;
    if (!png_image_begin_read_from_memory(&image, encoded.value().data(), encoded.value().size())) return 14;
    ScopeGuard free_image = [&] { png_image_free(&image); };
    if (image.width != 2 || image.height != 2) return 15;
    image.format = PNG_FORMAT_RGBA;
    uint8_t pixels[16] {};
    if (!png_image_finish_read(&image, nullptr, pixels, 0, nullptr)) return 16;
    for (int y = 0; y < 2; ++y) for (int x = 0; x < 2; ++x) {
        auto c = bitmap->get_pixel(x, y);
        auto i = 4 * (2 * y + x);
        if (pixels[i] != c.red() || pixels[i+1] != c.green() || pixels[i+2] != c.blue() || pixels[i+3] != c.alpha()) return 17;
    }
    return 0;
}
