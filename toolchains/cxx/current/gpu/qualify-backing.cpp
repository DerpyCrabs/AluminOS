// SPDX-License-Identifier: MIT
#include "NativeSkiaBackend.h"
#include <AK/ScopeGuard.h>
#include <Compositor/BackingStoreManager.h>
#include <LibGfx/Bitmap.h>
#include <core/SkCanvas.h>
#include <time.h>
#include <sched.h>
#include <stdio.h>

namespace {
u64 now_ns()
{
    timespec t {};
    VERIFY(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return u64(t.tv_sec) * 1000000000 + t.tv_nsec;
}
bool pixels(NativeSkiaBackend& backend, Gfx::PaintingSurface& surface, Gfx::Color expected)
{
    auto published = backend.publish(surface);
    if (!published.has_value()) return false;
    ScopeGuard release = [&] { published->release(published->owner); };
    auto deadline = now_ns() + 2000000000;
    for (;;) {
        auto status = published->poll_ready(published->owner);
        if (status == VK_SUCCESS) break;
        if (status != VK_NOT_READY || now_ns() >= deadline) return false;
        sched_yield();
    }
    // Readback belongs only to this finite qualification oracle.
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, surface.size()));
    surface.read_into_bitmap(*bitmap);
    for (int y = 0; y < bitmap->height(); ++y)
        for (int x = 0; x < bitmap->width(); ++x)
            if (bitmap->get_pixel(x, y) != expected) return false;
    return true;
}
}
int current_native_backing_probe(NativeSkiaBackend& backend)
{
    using Manager = Compositor::BackingStoreManager;
    Manager stores;
    RefPtr<Gfx::SkiaBackendContext> context = backend;
    auto allocation = stores.resize_backing_stores_if_needed({63, 31}, Compositing::WindowResizingInProgress::No, true);
    if (!allocation.has_value()) return 70;
    auto first = stores.allocate_backing_stores(*allocation, context, true, Manager::GpuSharing::NativeSurfaces);
    if (!first.has_value() || first->native_surfaces.size() != 2 || !first->shared_images.is_empty()) return 71;
    for (auto const& surface : first->native_surfaces)
        if (surface->skia_backend_context() != context.ptr()) return 72;
    auto a = stores.acquire_render_target({{}, {63, 31}});
    if (!a.has_value()) return 73;
    a->surface.canvas().clear(SK_ColorRED);
    if (!pixels(backend, a->surface, Gfx::Color::Red)) return 74;
    stores.complete_rendering(a->bitmap_id, true);
    auto b = stores.acquire_render_target({{}, {63, 31}});
    if (!b.has_value() || b->bitmap_id == a->bitmap_id) return 75;
    b->surface.canvas().clear(SK_ColorBLUE);
    if (!pixels(backend, b->surface, Gfx::Color::Blue)) return 76;
    stores.complete_rendering(b->bitmap_id, true);
    if (stores.has_available_buffer() || stores.acquire_render_target({{}, {63, 31}}).has_value()) return 77;
    if (!stores.release_buffer(a->bitmap_id) || stores.release_buffer(a->bitmap_id)) return 78;
    auto reused = stores.acquire_render_target({{}, {63, 31}});
    if (!reused.has_value() || &reused->surface != &a->surface) return 79;
    stores.complete_rendering(reused->bitmap_id, true);
    // The client still owns both old surfaces while the window is resized.
    allocation = stores.resize_backing_stores_if_needed({97, 53}, Compositing::WindowResizingInProgress::No, true);
    if (!allocation.has_value()) return 80;
    auto second = stores.allocate_backing_stores(*allocation, context, true, Manager::GpuSharing::NativeSurfaces);
    if (!second.has_value() || second->native_surfaces.size() != 2 || !second->shared_images.is_empty()) return 81;
    if (stores.release_buffer(a->bitmap_id) || stores.release_buffer(b->bitmap_id)) return 82;
    if (!pixels(backend, a->surface, Gfx::Color::Red) || !pixels(backend, b->surface, Gfx::Color::Blue)) return 83;
    auto resized = stores.acquire_render_target({{}, {97, 53}});
    if (!resized.has_value() || resized->surface.size() != Gfx::IntSize(97, 53)) return 84;
    resized->surface.canvas().clear(SK_ColorGREEN);
    if (!pixels(backend, resized->surface, Gfx::Color(0, 255, 0))) return 85;
    stores.complete_rendering(resized->bitmap_id, true);
    if (!stores.release_buffer(resized->bitmap_id) || backend.publication_count()) return 86;
    fprintf(stderr, "current-backing: gpu-surfaces=2 shared-cpu-images=0 blocked-reuse=verified resize-retention=verified pixels=verified\n");
    return 0;
}
