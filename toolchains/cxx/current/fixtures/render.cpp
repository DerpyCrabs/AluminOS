// SPDX-License-Identifier: MIT
#include <Compositor/DisplayListPlayerSkia.h>
#include <Compositor/DisplayListRasterCache.h>
#include <Compositor/PaintingSurface.h>
#include <LibCompositing/DisplayList/DisplayListResourceStorage.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <stdio.h>

uint32_t current_render_probe(Compositing::DisplayList const& list,
    Compositing::AccumulatedVisualContextTree const& tree,
    Compositing::DisplayListResourceStorage const& resources,
    Compositing::ScrollStateSnapshot const& scroll)
{
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, {128, 64}));
    for (int y = 0; y < 64; ++y)
        for (int x = 0; x < 128; ++x)
            bitmap->set_pixel(x, y, Gfx::Color::Transparent);
    auto surface = Gfx::PaintingSurface::wrap_bitmap(*bitmap);
    Compositor::DisplayListRasterCache cache;
    Compositor::DisplayListPlayerSkia player;
    player.execute(list, tree, resources, cache, scroll, surface, nullptr, nullptr);
    player.flush(*surface);
    auto background = Gfx::Color(12, 34, 56);
    if (bitmap->get_pixel(85, 30) != background) return 54;
    unsigned text_pixels = 0;
    for (int y = 12; y < 30; ++y)
        for (int x = 10; x < 75; ++x)
            if (auto color = bitmap->get_pixel(x, y); color.alpha() && color != background)
                ++text_pixels;
    if (text_pixels < 20) return 55;
    auto png = MUST(Gfx::PNGWriter::encode(*bitmap));
    fprintf(stderr, "current-render: text-pixels=%u png=", text_pixels);
    for (auto byte : png.bytes()) fprintf(stderr, "%02x", byte);
    fprintf(stderr, "\n");
    return 0;
}
