// SPDX-License-Identifier: MIT
#include "KernelGpuRenderer.h"
#include "../gpu/NativeGpuRenderer.h"
#include "../gpu/NativeVideoDecoder.h"
#include "../runtime/CompositorEventLoop.h"
#include <AK/Atomic.h>
#include <stdio.h>
extern "C" {
u32 aluminos_gpu_v1_context(aluminos_skia_context*);
u32 aluminos_gpu_v1_can_record();
u32 aluminos_gpu_v1_live(u64);
void aluminos_gpu_v1_notify();
void aluminos_gpu_v1_paint_begin(u64, u64);
void aluminos_gpu_v1_video_sample(u64, u64, u64, i64, i64, i64, i64, u64, u32);
}
namespace {
struct Renderer {
    OwnPtr<Core::EventLoop> loop;
    Optional<AluminOS::CompositorEventLoop> dispatch;
    RefPtr<NativeSkiaBackend> backend;
    Optional<AluminOS::NativeGpuRenderer> output;
    u64 frames { 0 };
};
Renderer* renderer;
bool started;
RefPtr<Core::WeakEventLoopReference> owner;
AK::Atomic<bool> ready { false };
}
extern "C" void aluminos_gpu_renderer_start()
{
    VERIFY(!started);
    started = true;
    aluminos_skia_context context {};
    VERIFY(aluminos_gpu_v1_context(&context));
    renderer = new Renderer;
    renderer->loop = make<Core::EventLoop>();
    renderer->dispatch.emplace(*renderer->loop, AluminOS::kernel_compositor_loop_driver());
    renderer->backend = NativeSkiaBackend::create(context);
    VERIFY(renderer->backend);
    renderer->output.emplace(*renderer->backend, AluminOS::NativeGpuRenderer::Sink {
        [] { return aluminos_gpu_v1_can_record() != 0; },
        [](u64 view) { return aluminos_gpu_v1_live(view) != 0; },
        [](auto const& frame) {
            aluminos_gpu_v1_paint_begin(frame.capture->view, ++renderer->frames);
            for (auto const& video : frame.video_samples)
                aluminos_gpu_v1_video_sample(frame.capture->view,renderer->frames,video.id,video.timestamp_ns,video.duration_ns,video.sampled_ns,video.clock_ns,video.clock_epoch,video.clock_flags);
            return aluminos_gpu_v1_publish(frame.capture->id, frame.capture->revision, &frame.image,
                frame.previous_publication, frame.publication, frame.damage.x(), frame.damage.y(), frame.damage.width(), frame.damage.height()) != 0;
        },
        [] { aluminos_gpu_v1_notify(); },
    });
    owner = Core::EventLoop::current_weak();
    AluminOS::install_native_video_device(context);
    ready.store(true, AK::MemoryOrder::memory_order_release);
    fprintf(stderr,"AluminOS: current-browser GPU owner ready\n");
}
extern "C" bool aluminos_gpu_renderer_pump()
{
    VERIFY(renderer);
    // Always service IPC and timers, even when the native scene cannot accept a
    // frame. Otherwise buffer release and component shutdown can deadlock.
    auto dispatched = renderer->dispatch->pump();
    return renderer->output->pump() || dispatched != 0;
}
extern "C" void aluminos_gpu_renderer_activity()
{
    VERIFY(renderer);
    renderer->backend->note_render_activity();
}
extern "C" void aluminos_gpu_renderer_shutdown()
{
    VERIFY(renderer);
    // Joined components may have queued their final cross-owner video releases.
    renderer->dispatch->pump();
    // The frontend must join its hosted services before native device teardown.
    VERIFY(renderer->output->finish());
    ready.store(false, AK::MemoryOrder::memory_order_release);
    renderer->output.clear();
    renderer->dispatch.clear();
    renderer->backend.clear();
    AluminOS::remove_native_video_device();
    renderer->loop.clear();
    // The immutable owner handle remains until process teardown; take() then
    // reports a closed loop. Readers never race mutation of this RefPtr.
    delete renderer;
    renderer = nullptr;
}
namespace AluminOS {
RefPtr<Core::WeakEventLoopReference> kernel_gpu_renderer_owner()
{
    if (!ready.load(AK::MemoryOrder::memory_order_acquire)) return {};
    return owner;
}
RefPtr<Gfx::SkiaBackendContext> kernel_gpu_renderer_backend()
{
    VERIFY(renderer && ready.load());
    renderer->backend->assert_owner();
    return renderer->backend;
}
NonnullOwnPtr<NativePresentation> kernel_gpu_renderer_presentation(u64 producer)
{
    VERIFY(renderer && ready.load());
    return MUST(renderer->output->create_presentation(producer));
}
}
