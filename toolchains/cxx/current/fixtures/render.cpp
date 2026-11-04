// SPDX-License-Identifier: MIT
#include <Compositor/DisplayListPlayerSkia.h>
#include <Compositor/DisplayListRasterCache.h>
#include <Compositor/PaintingSurface.h>
#include <LibCompositing/DisplayList/DisplayListResourceStorage.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <stdio.h>
#ifdef ALUMINOS_CURRENT_GPU_PAGE
#include "../gpu/NativeSkiaBackend.h"
#include <AK/ScopeGuard.h>
#include <core/SkCanvas.h>
#include <time.h>
#include <sched.h>
static bool gpu_page_verified;
bool current_gpu_page_verified() { return gpu_page_verified; }
static uint64_t now_ns()
{
    timespec t {};
    VERIFY(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return uint64_t(t.tv_sec) * 1000000000 + t.tv_nsec;
}
#else
class NativeSkiaBackend;
#endif

uint32_t current_render_probe(Compositing::DisplayList const& list,
    Compositing::AccumulatedVisualContextTree const& tree,
    Compositing::DisplayListResourceStorage const& resources,
    Compositing::ScrollStateSnapshot const& scroll, [[maybe_unused]] NativeSkiaBackend* backend)
{
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, {128, 64}));
    for (int y = 0; y < 64; ++y)
        for (int x = 0; x < 128; ++x)
            bitmap->set_pixel(x, y, Gfx::Color::Transparent);
    auto surface = Gfx::PaintingSurface::wrap_bitmap(*bitmap);
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    if (!backend) return 57;
    surface = Gfx::PaintingSurface::create_with_size({128, 64}, Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied, backend);
    if (!surface->skia_backend_context()) return 58;
    surface->canvas().clear(SK_ColorTRANSPARENT);
#endif
    Compositor::DisplayListRasterCache cache;
    Compositor::DisplayListPlayerSkia player;
    player.execute(list, tree, resources, cache, scroll, surface, nullptr, nullptr);
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    // Exercise the asynchronous production publication boundary. Only this
    // finite pixel oracle polls and reads back; the renderer retains GPU images.
    auto publication = backend->publish(surface);
    if (!publication.has_value()) return 59;
    ScopeGuard release = [&] { publication->release(publication->owner); };
    auto deadline = now_ns() + 2000000000;
    for (;;) {
        auto result = publication->poll_ready(publication->owner);
        if (result == VK_SUCCESS) break;
        if (result != VK_NOT_READY || now_ns() >= deadline) return 60;
        sched_yield();
    }
    surface->read_into_bitmap(*bitmap);
#else
    player.flush(*surface);
#endif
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
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    gpu_page_verified = true;
    fprintf(stderr, "current-render: gpu=ganesh-vulkan text-pixels=%u background=verified readback=qualification\n", text_pixels);
#endif
    return 0;
}
