// SPDX-License-Identifier: MIT
#include <LibCore/AnonymousBuffer.h>
#include <LibCore/MappedFile.h>
#include <LibGfx/Font/Font.h>
#include <LibGfx/Font/FontCatalog.h>
#include <LibGfx/Font/SharedFontProvider.h>
#include <LibWebView/FontService.h>
#include <page-font.h>
#include <stdio.h>
#include <fcntl.h>
#include <unistd.h>

uint32_t current_fonts_probe()
{
    auto invalid = MUST(Core::AnonymousBuffer::create_with_size(16));
    if (!Gfx::SharedFontProvider::create_from_owned_catalog(invalid, 1, {}).is_error()) return 122;
    auto builder = MUST(Gfx::FontCatalogBuilder::create(7));
    auto serialized = MUST(builder->serialize());
    auto storage = MUST(Core::AnonymousBuffer::create_with_size(serialized.size()));
    serialized.bytes().copy_to({ storage.data<u8>(), storage.size() });
    if (!Gfx::SharedFontProvider::create_from_owned_catalog(storage, 8, {}).is_error()) return 123;
    auto empty = MUST(Gfx::SharedFontProvider::create_from_owned_catalog(storage, 7, {}));
    storage = {};
    if (empty->get_typeface_by_id(7, 1)) return 124;

    auto fd = open("/native-font-SerenitySans.ttf", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return 126;
    size_t offset = 0;
    while (offset < sizeof(page_font_data)) {
        auto count = write(fd, page_font_data + offset, sizeof(page_font_data) - offset);
        if (count <= 0) { close(fd); return 127; }
        offset += count;
    }
    if (close(fd) != 0) return 127;
    RefPtr<WebView::FontService> service = WebView::FontService::create({ "/"_string });
    auto provider = MUST(service->create_native_provider());
    service = nullptr; // The provider owns both catalog storage and broker callbacks.
    auto font = provider->get_font("SerenitySans"_fly_string, 14, 400, 5, 0);
    if (!font || font->horizontal_advance_of_code_point('M').value_or(0) <= 0) return 128;
    unsigned faces = 0;
    provider->for_each_typeface_with_family_name("SerenitySans"_fly_string, [&](auto const&) { ++faces; });
    if (!faces) return 129;
    auto snapshot = MUST(Core::MappedFile::map("/native-font-SerenitySans.ttf"sv));
    auto original = snapshot->bytes()[0];
    auto replacement = static_cast<u8>(original ^ 0xff);
    fd = open("/native-font-SerenitySans.ttf", O_WRONLY);
    if (fd < 0 || write(fd, &replacement, 1) != 1 || close(fd) != 0) return 133;
    if (snapshot->bytes()[0] != original) return 134;
    if (provider->get_font("SerenitySans"_fly_string, 14, 400, 5, 0) != font) return 130;
    fprintf(stderr, "current-fonts: owned-catalog=verified malformed=rejected generation=checked file-font=loaded snapshot=isolated broker-owner=retained cached-font=reused\n");
    return 0;
}
