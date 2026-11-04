/* SPDX-License-Identifier: MIT */
#include "NativeGpuWork.h"
#include "NativeGpuSurfacePool.h"
#include <AK/HashMap.h>
#include <stdio.h>
#include <AK/OwnPtr.h>
#include <AK/Vector.h>
#include <LibThreading/Mutex.h>
#include <LibWeb/Painting/DisplayListPlayerSkia.h>

extern "C" {
u32 aluminos_gpu_v1_context(aluminos_skia_context*);
u32 aluminos_gpu_v1_can_record();
u32 aluminos_gpu_v1_live(u64);
void aluminos_gpu_v1_notify();
void aluminos_gpu_v1_paint_begin(u64 view, u64 frame);
// Takes publication ownership on success, even if the window closed meanwhile.
// The native task polls producer readiness before import or cancellation.
u32 aluminos_gpu_v1_publish(u64 capture, u64 revision, aluminos_nvk_published_image const*);
}
namespace {
struct Work {
    NativeFrameCapture capture;
    u64 revision;
    NonnullRefPtr<Web::Painting::DisplayList> list;
    Web::Painting::ScrollStateSnapshotByDisplayList scroll;
    u64 order { 0 };
};
Threading::Mutex queue_mutex;
Vector<OwnPtr<Work>> queue;
u64 next_order;
bool closed;
RefPtr<NativeSkiaBackend> backend;
HashMap<u64, OwnPtr<NativeGpuSurfacePool>> pools;
constexpr size_t queue_limit = 64; // plus at most one executing work item

// Return displaced ownership; dropping a display list/capture must never run
// under queue_mutex, because capture release enters the native metadata registry.
OwnPtr<Work> requeue(OwnPtr<Work> work)
{
    Threading::MutexLocker lock(queue_mutex);
    if (closed)
        return work;
    for (auto& queued : queue) {
        if (queued->capture.coordinates().view != work->capture.coordinates().view)
            continue;
        if (queued->order > work->order)
            return work;
        queued.swap(work);
        return work;
    }
    queue.append(move(work));
    return nullptr;
}
}

bool native_gpu_submit(NativeFrameCapture capture, u64 revision,
    NonnullRefPtr<Web::Painting::DisplayList> list, Web::Painting::ScrollStateSnapshotByDisplayList scroll)
{
    VERIFY(capture.id() && capture.coordinates().view);
    OwnPtr<Work> work = make<Work>(Work { move(capture), revision, move(list), move(scroll) });
    OwnPtr<Work> displaced;
    {
        Threading::MutexLocker lock(queue_mutex);
        if (closed)
            return false;
        for (auto& queued : queue) {
            if (queued->capture.coordinates().view != work->capture.coordinates().view)
                continue;
            VERIFY(next_order != NumericLimits<u64>::max());
            work->order = ++next_order;
            displaced = move(queued);
            queued = move(work);
            break;
        }
        if (work) {
            if (queue.size() >= queue_limit)
                return false;
            VERIFY(next_order != NumericLimits<u64>::max());
            work->order = ++next_order;
            queue.append(move(work));
        }
    }
    displaced.clear();
    aluminos_gpu_v1_notify();
    return true;
}

extern "C" void aluminos_gpu_renderer_start()
{
    VERIFY(!backend);
    aluminos_skia_context context {};
    VERIFY(aluminos_gpu_v1_context(&context));
    backend = NativeSkiaBackend::create(context);
    VERIFY(backend);
    fprintf(stderr, "AluminOS: SKIA browser-backend started\n");
}

extern "C" bool aluminos_gpu_renderer_pump()
{
    VERIFY(backend);
    if (!aluminos_gpu_v1_can_record())
        return false;
    Vector<u64> retired;
    for (auto const& entry : pools) {
        if (!aluminos_gpu_v1_live(entry.key))
            retired.append(entry.key);
    }
    for (auto view : retired)
        pools.remove(view);
    OwnPtr<Work> work;
    {
        Threading::MutexLocker lock(queue_mutex);
        if (closed || queue.is_empty())
            return false;
        size_t oldest = 0;
        for (size_t i = 1; i < queue.size(); ++i) {
            if (queue[i]->order < queue[oldest]->order)
                oldest = i;
        }
        work = queue.take(oldest);
    }
    auto coordinates = work->capture.coordinates();
    if (!aluminos_gpu_v1_live(coordinates.view))
        return true;
    auto it = pools.find(coordinates.view);
    if (it == pools.end()) {
        pools.set(coordinates.view, make<NativeGpuSurfacePool>(*backend));
        it = pools.find(coordinates.view);
    }
    auto surface = it->value->acquire({static_cast<int>(coordinates.width), static_cast<int>(coordinates.height)});
    if (!surface) {
        auto displaced = requeue(move(work));
        return false;
    }
    static size_t recordings;
    ++recordings;
    if (recordings <= 3) {
        size_t kinds[32] {};
        for (auto const& item : work->list->commands()) {
            VERIFY(item.command.index() < 32);
            ++kinds[item.command.index()];
        }
        fprintf(stderr, "AluminOS: GPU display-list frame=%zu view=%llu commands=%zu kinds=", recordings, static_cast<unsigned long long>(coordinates.view), work->list->commands().size());
        for (size_t i=0; i<32; ++i) if(kinds[i]) fprintf(stderr, "%zu:%zu,", i, kinds[i]);
        fprintf(stderr, "\n");
    }
    aluminos_gpu_v1_paint_begin(coordinates.view, recordings);
    {
        Web::Painting::DisplayListPlayerSkia player(backend);
        player.execute(*work->list, move(work->scroll), *surface);
    }
    auto publication = backend->publish(*surface);
    VERIFY(publication.has_value());
    VERIFY(aluminos_gpu_v1_publish(work->capture.id(), work->revision, &publication.value()));
    return true;
}

extern "C" void aluminos_gpu_renderer_shutdown()
{
    Vector<OwnPtr<Work>> discarded;
    {
        Threading::MutexLocker lock(queue_mutex);
        closed = true;
        discarded = move(queue);
    }
    discarded.clear();
    pools.clear();
    // Imported publications retain their own backend references. Their final
    // release occurs inside scene teardown, before the shared device is destroyed.
    backend.clear();
}
