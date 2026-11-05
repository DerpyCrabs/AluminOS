// SPDX-License-Identifier: MIT
#include "NativeSkiaBackend.h"
#include "NativeGpuPresentation.h"
#include <AK/ScopeGuard.h>
#include <Compositor/BackingStoreManager.h>
#include <LibGfx/Bitmap.h>
#include <core/SkCanvas.h>
#include <time.h>
#include <sched.h>
#include <stdio.h>

namespace {
unsigned capture_releases;
void release_capture(u64 id) { VERIFY(id >= 1 && id <= 8); ++capture_releases; }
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
void presentation_probe(NativeSkiaBackend& backend)
{
    using Manager = Compositor::BackingStoreManager;
    using Frame = AluminOS::NativeGpuPresentation::Frame;
    Manager stores;
    RefPtr<Gfx::SkiaBackendContext> device = backend;
    Web::CompositorContextId context { 1 };
    Vector<Frame> readers;
    bool reject = false;
    unsigned released = 0, stopped = 0, unbound = 0, captures = 0;
    capture_releases = 0;
    auto finish = [](Frame frame) {
        auto deadline = now_ns() + 2000000000;
        for (;;) {
            auto status = frame.image.poll_ready(frame.image.owner);
            if (status == VK_SUCCESS) break;
            VERIFY(status == VK_NOT_READY && now_ns() < deadline);
            sched_yield();
        }
        frame.image.release(frame.image.owner);
    };
    AluminOS::NativeGpuPresentation presentation(backend, [&](Frame const& frame) {
        VERIFY(frame.context == context && frame.scale == 1.0);
        VERIFY(frame.capture && frame.capture->id == captures && frame.capture->view == 7
            && frame.capture->width == 32 && frame.capture->height == 16);
        VERIFY(frame.content == Gfx::IntRect(0, 0, 32, 16));
        VERIFY(frame.damage == Gfx::IntRect(1, 2, 3, 4));
        if (reject) return false;
        readers.append(frame);
        return true;
    }, [&](auto id) { VERIFY(id == context); ++unbound; }, [&] {
        ++stopped;
        while (!readers.is_empty()) finish(readers.take_last());
    });
    presentation.set_release_callback([&](auto id, i32 bitmap) {
        VERIFY(id == context);
        ++released;
        stores.release_buffer(bitmap); // Retired generations deliberately no-op.
    });
    auto allocate = [&](Gfx::IntSize size) {
        auto allocation = stores.resize_backing_stores_if_needed(size, Compositing::WindowResizingInProgress::No, true);
        VERIFY(allocation.has_value());
        auto buffers = stores.allocate_backing_stores(*allocation, device, true, Manager::GpuSharing::NativeSurfaces);
        VERIFY(buffers.has_value() && buffers->shared_images.is_empty());
        presentation.allocate(context, move(buffers->bitmap_ids), move(buffers->native_surfaces));
    };
    auto submit = [&] {
        auto target = stores.acquire_render_target({{}, {32, 16}});
        VERIFY(target.has_value());
        target->surface.canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id, true);
        auto capture = AluminOS::NativeFrameCapture::adopt(++captures, 7, captures, 32, 16, release_capture);
        presentation.present_with_capture(context, {0, 0, 32, 16}, {1, 2, 3, 4}, target->bitmap_id, 1.0, move(capture));
    };
    allocate({32, 16});
    submit(); submit();
    VERIFY(readers.size() == 2 && !released && !stores.has_available_buffer());
    VERIFY(backend.publication_count() == 2 && capture_releases == 0);
    finish(readers.take(0));
    VERIFY(released == 1 && capture_releases == 1 && stores.has_available_buffer());
    submit();
    VERIFY(!stores.has_available_buffer() && readers.size() == 2);
    // Reallocation cannot free images still read by the consumer. Old releases
    // must not release a newly allocated buffer with a different identity.
    allocate({48, 24});
    submit(); submit();
    VERIFY(readers.size() == 4 && backend.publication_count() == 4);
    finish(readers.take(0)); finish(readers.take(0));
    VERIFY(!stores.has_available_buffer() && backend.publication_count() == 2);
    finish(readers.take(0));
    reject = true;
    submit();
    VERIFY(stores.has_available_buffer() && readers.size() == 1 && backend.publication_count() == 1);
    presentation.unbind(context);
    VERIFY(unbound == 1 && readers.size() == 1 && backend.publication_count() == 1);
    reject = false;
    allocate({64, 32});
    submit(); submit();
    VERIFY(readers.size() == 3 && !stores.has_available_buffer());
    finish(readers.take(0));
    VERIFY(!stores.has_available_buffer() && backend.publication_count() == 2);
    presentation.shutdown(); presentation.shutdown();
    VERIFY(stopped == 1 && readers.is_empty() && backend.publication_count() == 0 && released == 8 && captures == 8 && capture_releases == 8);
    fprintf(stderr, "current-gpu-presentation: cpu-copy=none lease-retirement=verified blocked-reuse=verified resize-retention=verified rejection=verified unbind-rebind=verified shutdown=verified\n");
}
void detached_presentation_probe(NativeSkiaBackend& backend)
{
    Optional<aluminos_nvk_published_image> reader;
    unsigned stopped = 0;
    {
        Compositor::BackingStoreManager stores;
        auto allocation = stores.resize_backing_stores_if_needed({32, 16}, Compositing::WindowResizingInProgress::No, true);
        VERIFY(allocation.has_value());
        auto buffers = stores.allocate_backing_stores(*allocation, RefPtr<Gfx::SkiaBackendContext>(backend), true,
            Compositor::BackingStoreManager::GpuSharing::NativeSurfaces);
        VERIFY(buffers.has_value());
        AluminOS::NativeGpuPresentation presentation(backend, [&](auto const& frame) {
            VERIFY(!reader.has_value()); reader = frame.image; return true;
        }, [](auto) { }, [&] { ++stopped; });
        presentation.set_release_callback([](auto, auto) { VERIFY_NOT_REACHED(); });
        presentation.allocate(Web::CompositorContextId { 8 }, move(buffers->bitmap_ids), move(buffers->native_surfaces));
        auto target = stores.acquire_render_target({{}, {32, 16}});
        VERIFY(target.has_value());
        target->surface.canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id, true);
        presentation.present(Web::CompositorContextId { 8 }, {0, 0, 32, 16}, {0, 0, 32, 16}, target->bitmap_id, 1.0);
        presentation.shutdown(); presentation.shutdown();
        VERIFY(stopped == 1 && backend.publication_count() == 1);
    } // Presentation, backing stores and their callback have been destroyed.
    auto deadline = now_ns() + 2000000000;
    for (;;) {
        auto status = reader->poll_ready(reader->owner);
        if (status == VK_SUCCESS) break;
        VERIFY(status == VK_NOT_READY && now_ns() < deadline);
        sched_yield();
    }
    reader->release(reader->owner);
    reader.clear();
    VERIFY(backend.publication_count() == 0);
    fprintf(stderr, "current-gpu-presentation: detached-owner=destroyed pending-read=retained late-poll=verified late-release=verified closed-callback=suppressed publications=0\n");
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
    presentation_probe(backend);
    detached_presentation_probe(backend);
    return 0;
}
