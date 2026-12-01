// SPDX-License-Identifier: MIT
#include "NativeSkiaBackend.h"
#include "NativeGpuPresentation.h"
#include "NativeGpuFrameQueue.h"
#include "NativeGpuRenderer.h"
#include <AK/ScopeGuard.h>
#include <Compositor/CompositorCoreRustFFI.h>
#include <LibGfx/Bitmap.h>
#include <core/SkCanvas.h>
#include <time.h>
#include <sched.h>
#include <stdio.h>

namespace {
namespace FFI = Compositor::RustFFI;
class ProbeStores {
    AK_MAKE_NONCOPYABLE(ProbeStores);
public:
    explicit ProbeStores(NativeSkiaBackend& backend) : m_backend(backend) { }
    ~ProbeStores() { FFI::compositor_probe_stores_destroy(m_stores); }
    struct Publication {
        Vector<i32> bitmap_ids;
        Vector<NonnullRefPtr<Gfx::PaintingSurface>> native_surfaces;
    };
    Optional<Publication> allocate(Gfx::IntSize size)
    {
        struct Context { NativeSkiaBackend& backend; Publication buffers; } context { m_backend, {} };
        auto ok = FFI::compositor_probe_stores_allocate(m_stores, size, &context,
            [](void* opaque, Gfx::IntSize size, FFI::FfiNewStore* store) {
                auto& context = *static_cast<Context*>(opaque);
                auto surface = Gfx::PaintingSurface::try_create_with_size(size, Gfx::BitmapFormat::BGRA8888,
                    Gfx::AlphaType::Premultiplied, context.backend, {}, Gfx::PaintingSurface::TextAntialiasing::LCD);
                if (surface.is_error()) return false;
                auto owned = surface.release_value();
                if (owned->skia_backend_context() != &context.backend) return false;
                owned->ref();
                store->surface = owned.ptr();
                store->shared_image = &owned.leak_ref();
                store->destroy_shared_image = [](void* image) { static_cast<Gfx::PaintingSurface*>(image)->unref(); };
                return true;
            }, [](void* opaque, i32 id, void* image) {
                auto& buffers = static_cast<Context*>(opaque)->buffers;
                buffers.bitmap_ids.append(id);
                buffers.native_surfaces.append(adopt_ref(*static_cast<Gfx::PaintingSurface*>(image)));
            });
        if (!ok) return {};
        return move(context.buffers);
    }
    struct Target { i32 bitmap_id; NonnullRefPtr<Gfx::PaintingSurface> surface; };
    Optional<Target> acquire_render_target()
    {
        i32 id;
        auto* surface = FFI::compositor_probe_stores_acquire(m_stores, &id);
        if (!surface) return {};
        return Target { id, adopt_ref(*const_cast<Gfx::PaintingSurface*>(surface)) };
    }
    void complete_rendering(i32 id) { FFI::compositor_probe_stores_complete(m_stores, id); }
    bool release_buffer(i32 id) { return FFI::compositor_probe_stores_release(m_stores, id); }
    bool has_available_buffer() const { return FFI::compositor_probe_stores_available(m_stores); }
private:
    NativeSkiaBackend& m_backend;
    FFI::BackingStores* m_stores { FFI::compositor_probe_stores_create() };
};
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
    using Frame = AluminOS::NativeGpuPresentation::Frame;
    ProbeStores stores(backend);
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
        auto buffers = stores.allocate(size);
        VERIFY(buffers.has_value());
        presentation.allocate(context, move(buffers->bitmap_ids), move(buffers->native_surfaces));
    };
    auto submit = [&] {
        auto target = stores.acquire_render_target();
        VERIFY(target.has_value());
        target->surface->canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id);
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
void queue_policy_probe()
{
    struct Reader { unsigned releases { 0 }, polls { 0 }; AluminOS::NativeGpuFrameQueue* shutdown_queue { nullptr }; } readers[8];
    auto make_frame = [&](size_t index, u64 view) {
        aluminos_nvk_published_image image {};
        image.owner = &readers[index];
        image.release = [](void* owner) { auto& reader = *static_cast<Reader*>(owner); VERIFY(++reader.releases == 1); if (reader.shutdown_queue) reader.shutdown_queue->shutdown(); };
        image.poll_ready = [](void* owner) -> VkResult { ++static_cast<Reader*>(owner)->polls; return VK_NOT_READY; };
        return AluminOS::NativeGpuPresentation::Frame { Web::CompositorContextId { view }, {0,0,1,1}, {0,0,1,1}, 1, 1.0, image,
            AluminOS::NativeFrameCapture::adopt(index + 1, view, index + 1, 1, 1, [](u64) { }) };
    };
    AluminOS::NativeGpuFrameQueue queue(2);
    auto a = make_frame(0, 1), b = make_frame(1, 2), c = make_frame(2, 3), replacement = make_frame(3, 1);
    VERIFY(queue.admit(1, a) && queue.admit(1, b));
    VERIFY(!queue.admit(1, c) && readers[2].releases == 0);
    c.image.release(c.image.owner); // Rejection never steals the caller's owner.
    VERIFY(queue.admit(1, replacement) && readers[0].releases == 1 && queue.size() == 2);
    queue.unbind(2, Web::CompositorContextId { 1 }); // Other producer cannot revoke it.
    VERIFY(queue.size() == 2);
    VERIFY(queue.dispatch([&](auto const& frame) { VERIFY(frame.capture->id == 4); frame.image.release(frame.image.owner); return true; }));
    VERIFY(readers[3].releases == 1 && queue.size() == 1);
    queue.remove_producer(1);
    VERIFY(readers[1].releases == 1 && queue.size() == 0);
    auto d = make_frame(4, 4), e = make_frame(5, 5);
    VERIFY(queue.admit(2, d));
    queue.shutdown(); queue.shutdown();
    VERIFY(readers[4].releases == 1 && !queue.admit(2, e) && readers[5].releases == 0);
    e.image.release(e.image.owner);
    AluminOS::NativeGpuFrameQueue nested(2);
    auto f = make_frame(6, 6), g = make_frame(7, 7);
    readers[6].shutdown_queue = &nested;
    VERIFY(nested.admit(1, f) && nested.admit(1, g));
    nested.unbind(1, Web::CompositorContextId { 6 });
    VERIFY(nested.size() == 0);
    for (auto const& reader : readers) VERIFY(reader.releases == 1 && reader.polls == 0);
    fprintf(stderr, "current-gpu-frame-queue: capacity=bounded full-replacement=accepted rejected-owner=retained producer-isolation=verified shutdown=idempotent release-reentry=safe gpu-polls=0\n");
}
void renderer_probe(NativeSkiaBackend& backend)
{
    using Frame = AluminOS::NativeGpuPresentation::Frame;
    bool ready = false, live = true;
    unsigned wakes = 0, releases = 0;
    Vector<Frame> readers;
    AluminOS::NativeGpuRenderer renderer(backend, {
        [&] { return ready; }, [&](u64 view) { VERIFY(view == 91); return live; },
        [&](Frame const& frame) { readers.append(frame); return true; }, [&] { ++wakes; },
    });
    OwnPtr<AluminOS::NativePresentation> presentation = MUST(renderer.create_presentation(81));
    VERIFY(renderer.create_presentation(81).is_error());
    ProbeStores stores(backend);
    auto buffers = stores.allocate({32,16});
    VERIFY(buffers.has_value());
    presentation->allocate(Web::CompositorContextId {91}, move(buffers->bitmap_ids), move(buffers->native_surfaces));
    presentation->set_release_callback([&](auto, i32 bitmap) { ++releases; stores.release_buffer(bitmap); });
    auto submit = [&](u64 revision) {
        auto target = stores.acquire_render_target();
        VERIFY(target.has_value());
        target->surface->canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id);
        presentation->present_with_capture(Web::CompositorContextId {91}, {0,0,32,16}, {0,0,32,16}, target->bitmap_id, 1,
            AluminOS::NativeFrameCapture::adopt(revision,91,revision,32,16,[](u64) {}));
    };
    submit(1); submit(2);
    VERIFY(wakes == 2 && releases == 1 && !renderer.pump() && readers.is_empty());
    ready = true;
    VERIFY(renderer.pump() && readers.size() == 1 && readers[0].capture->revision == 2);
    submit(3);
    ready = false; live = false;
    VERIFY(renderer.pump() && releases == 2); // Cancel a closed view while output is blocked.
    submit(4);
    VERIFY(releases == 3); // Closed views cannot admit a fresh publication.
    VERIFY(!renderer.finish()); // A live presenter prevents owner teardown.
    VERIFY(renderer.create_presentation(82).is_error());
    presentation->shutdown();
    presentation.clear();
    VERIFY(renderer.finish());
    // The native scene may retain the accepted image past presentation shutdown.
    auto& image = readers[0].image;
    auto deadline = now_ns() + 2000000000;
    for (;;) {
        auto status = image.poll_ready(image.owner);
        if (status == VK_SUCCESS) break;
        VERIFY(status == VK_NOT_READY && now_ns() < deadline);
        sched_yield();
    }
    image.release(image.owner);
    VERIFY(releases == 3 && backend.publication_count() == 0);
    fprintf(stderr,"current-gpu-renderer: coalescing=verified backpressure=retained closed-view=cancelled stop=joined leases=independent cpu-readbacks=0\n");
}
void queued_presentation_probe(NativeSkiaBackend& backend)
{
    using Frame = AluminOS::NativeGpuPresentation::Frame;
    AluminOS::NativeGpuFrameQueue queue(2);
    ProbeStores stores(backend);
    auto buffers = stores.allocate({32, 16});
    VERIFY(buffers.has_value());
    unsigned released = 0;
    AluminOS::NativeGpuPresentation presentation(backend, [&](Frame const& frame) { return queue.admit(17, frame); },
        [&](auto context) { queue.unbind(17, context); }, [&] { queue.remove_producer(17); });
    presentation.set_release_callback([&](auto, i32 bitmap) { ++released; stores.release_buffer(bitmap); });
    presentation.allocate(Web::CompositorContextId { 7 }, move(buffers->bitmap_ids), move(buffers->native_surfaces));
    auto submit = [&](u64 view, u64 revision) {
        auto target = stores.acquire_render_target();
        VERIFY(target.has_value());
        target->surface->canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id);
        auto capture = AluminOS::NativeFrameCapture::adopt(revision, view, revision, 32, 16, [](u64) { });
        presentation.present_with_capture(Web::CompositorContextId { 7 }, {0,0,32,16}, {0,0,32,16}, target->bitmap_id, 1.0, move(capture));
    };
    submit(7, 1); submit(7, 2);
    VERIFY(queue.size() == 1 && released == 1 && backend.publication_count() == 1 && stores.has_available_buffer());
    VERIFY(!queue.dispatch([](Frame const& frame) { VERIFY(frame.capture->revision == 2); return false; }));
    VERIFY(queue.size() == 1 && released == 1);
    submit(8, 3);
    VERIFY(queue.size() == 2 && !stores.has_available_buffer());
    Vector<Frame> readers;
    VERIFY(queue.dispatch([&](Frame const& frame) { VERIFY(frame.capture->view == 7 && frame.capture->revision == 2); readers.append(frame); return true; }));
    VERIFY(queue.dispatch([&](Frame const& frame) { VERIFY(frame.capture->view == 8); readers.append(frame); return true; }));
    VERIFY(queue.size() == 0 && released == 1 && backend.publication_count() == 2);
    for (auto& frame : readers) {
        auto deadline = now_ns() + 2000000000;
        for (;;) {
            auto status = frame.image.poll_ready(frame.image.owner);
            if (status == VK_SUCCESS) break;
            VERIFY(status == VK_NOT_READY && now_ns() < deadline); sched_yield();
        }
        frame.image.release(frame.image.owner);
    }
    readers.clear();
    VERIFY(released == 3 && backend.publication_count() == 0);
    submit(7, 4);
    presentation.unbind(Web::CompositorContextId { 7 });
    VERIFY(queue.size() == 0 && released == 4 && backend.publication_count() == 0);
    presentation.shutdown();
    fprintf(stderr, "current-gpu-frame-queue: coalescing=latest backpressure=retained fairness=verified transfer=owned unbind=retired publications=0\n");
}
void detached_presentation_probe(NativeSkiaBackend& backend)
{
    Optional<aluminos_nvk_published_image> reader;
    unsigned stopped = 0;
    {
        ProbeStores stores(backend);
        auto buffers = stores.allocate({32, 16});
        VERIFY(buffers.has_value());
        AluminOS::NativeGpuPresentation presentation(backend, [&](auto const& frame) {
            VERIFY(!reader.has_value()); reader = frame.image; return true;
        }, [](auto) { }, [&] { ++stopped; });
        presentation.set_release_callback([](auto, auto) { VERIFY_NOT_REACHED(); });
        presentation.allocate(Web::CompositorContextId { 8 }, move(buffers->bitmap_ids), move(buffers->native_surfaces));
        auto target = stores.acquire_render_target();
        VERIFY(target.has_value());
        target->surface->canvas().clear(SK_ColorBLUE);
        stores.complete_rendering(target->bitmap_id);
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
    renderer_probe(backend);
    ProbeStores stores(backend);
    RefPtr<Gfx::SkiaBackendContext> context = backend;
    auto first = stores.allocate({63, 31});
    if (!first.has_value() || first->native_surfaces.size() != 2) return 71;
    for (auto const& surface : first->native_surfaces)
        if (surface->skia_backend_context() != context.ptr()) return 72;
    auto a = stores.acquire_render_target();
    if (!a.has_value()) return 73;
    a->surface->canvas().clear(SK_ColorRED);
    if (!pixels(backend, *a->surface, Gfx::Color::Red)) return 74;
    stores.complete_rendering(a->bitmap_id);
    auto b = stores.acquire_render_target();
    if (!b.has_value() || b->bitmap_id == a->bitmap_id) return 75;
    b->surface->canvas().clear(SK_ColorBLUE);
    if (!pixels(backend, *b->surface, Gfx::Color::Blue)) return 76;
    stores.complete_rendering(b->bitmap_id);
    if (stores.has_available_buffer() || stores.acquire_render_target().has_value()) return 77;
    if (!stores.release_buffer(a->bitmap_id) || stores.release_buffer(a->bitmap_id)) return 78;
    auto reused = stores.acquire_render_target();
    if (!reused.has_value() || reused->surface.ptr() != a->surface.ptr()) return 79;
    stores.complete_rendering(reused->bitmap_id);
    // The client still owns both old surfaces while the window is resized.
    auto second = stores.allocate({97, 53});
    if (!second.has_value() || second->native_surfaces.size() != 2) return 81;
    if (stores.release_buffer(a->bitmap_id) || stores.release_buffer(b->bitmap_id)) return 82;
    if (!pixels(backend, *a->surface, Gfx::Color::Red) || !pixels(backend, *b->surface, Gfx::Color::Blue)) return 83;
    auto resized = stores.acquire_render_target();
    if (!resized.has_value() || resized->surface->size() != Gfx::IntSize(97, 53)) return 84;
    resized->surface->canvas().clear(SK_ColorGREEN);
    if (!pixels(backend, *resized->surface, Gfx::Color(0, 255, 0))) return 85;
    stores.complete_rendering(resized->bitmap_id);
    if (!stores.release_buffer(resized->bitmap_id) || backend.publication_count()) return 86;
    fprintf(stderr, "current-backing: gpu-surfaces=2 shared-cpu-images=0 blocked-reuse=verified resize-retention=verified pixels=verified\n");
    presentation_probe(backend);
    detached_presentation_probe(backend);
    queue_policy_probe();
    queued_presentation_probe(backend);
    return 0;
}
