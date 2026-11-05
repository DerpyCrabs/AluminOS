/* SPDX-License-Identifier: MIT */
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "NativeSkiaBackend.h"
#include "NativeGpuSurfacePool.h"
#include "include/core/SkCanvas.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkSurface.h"
#include "include/gpu/ganesh/SkSurfaceGanesh.h"
#include "include/private/chromium/GrSurfaceCharacterization.h"
#include <LibGfx/Bitmap.h>
#include <core/SkPixmap.h>
#include <cstdio>
#include <ctime>
#include <sched.h>
#include <AK/ScopeGuard.h>
int current_native_video_sampling_probe(NativeSkiaBackend&, aluminos_skia_context const&);
int current_native_ffmpeg_video_probe(NativeSkiaBackend&, aluminos_skia_context const&);
int current_native_decoder_probe(NativeSkiaBackend&, aluminos_skia_context const&);
#ifdef ALUMINOS_CURRENT_GPU_PAGE
#include "../fixtures/EventLoop.h"
#include <LibCore/EventLoop.h>
uint32_t current_page_probe(NativeSkiaBackend*);
#endif

#ifdef ALUMINOS_CURRENT_BROWSER
#include "NativeGpuPresentation.h"
int current_native_backing_probe(NativeSkiaBackend&);
uint32_t current_webcontent_probe(bool, Gfx::SkiaBackendContext*);
uint32_t current_resources_probe();
#endif

namespace {
uint64_t now_ns() {
    timespec t{};clock_gettime(CLOCK_MONOTONIC,&t);
    return uint64_t(t.tv_sec)*1000000000ull+uint64_t(t.tv_nsec);
}
template<class Poll> VkResult bounded_poll(Poll poll) {
    auto deadline=now_ns()+2000000000ull;
    for(;;){auto r=poll();if(r!=VK_NOT_READY)return r;
        if(now_ns()>=deadline)return VK_TIMEOUT;
        sched_yield();}
}
}


extern "C" int aluminos_skia_qualify(aluminos_nvk_scene* scene,void* receiver_owner,aluminos_skia_receiver receive) {
    if(!receive)return 1;
    aluminos_skia_context native{};
    if (aluminos_nvk_scene_skia_context(scene,&native)!=VK_SUCCESS) return 1;
    auto backend=NativeSkiaBackend::create(native);
    if(!backend)return 3;
    auto allocator=backend->allocator_for_diagnostics();
    if (auto error=current_native_video_sampling_probe(*backend,native)) return error;
    if (auto error=current_native_ffmpeg_video_probe(*backend,native)) return error;
    if (auto error=current_native_decoder_probe(*backend,native)) return error;
#ifdef ALUMINOS_CURRENT_BROWSER
    if (auto error = current_native_backing_probe(*backend)) return error;
#endif
#ifdef ALUMINOS_CURRENT_GPU_PAGE
    {
        install_probe_event_loop();
        Core::EventLoop loop;
#ifdef ALUMINOS_CURRENT_BROWSER
        if (auto error = current_resources_probe()) return error;
#endif
        if (auto error = current_page_probe(backend.ptr())) return error;
#ifdef ALUMINOS_CURRENT_BROWSER
        if (auto error = current_webcontent_probe(true, backend.ptr())) return error;
#endif
    }
#endif
    {
        auto cpu=Gfx::PaintingSurface::create_with_size(Gfx::IntSize{2,2},Gfx::BitmapFormat::RGBA8888,Gfx::AlphaType::Premultiplied);
        cpu->sk_surface().getCanvas()->clear(SK_ColorGREEN);
        SkPixmap pixels;
        if(!cpu->sk_surface().peekPixels(&pixels) || *pixels.addr32(1,1)!=0xff00ff00 || backend->publish(cpu).has_value())return 17;
        if(backend->publication_count()!=0)return 18;
    }
    {
        // Qualification-only readback separates multisample A8 allocation,
        // clear and resolve from the stencil/path operations of a Skia atlas.
        auto check_msaa = [&]() -> int {
            auto info = SkImageInfo::MakeA8(64,64);
            auto target = SkSurfaces::RenderTarget(backend->sk_context(), skgpu::Budgeted::kNo,
                info, 4, kTopLeft_GrSurfaceOrigin, nullptr);
            if (!target) return 26;
            target->getCanvas()->clear(SK_ColorWHITE);
            GrSurfaceCharacterization characterization;
            if (!target->characterize(&characterization) || characterization.sampleCount() != 4) return 27;
            uint8_t observed[64*64] {};
            if (!target->readPixels(info,observed,64,0,0)) return 28;
            for (auto pixel : observed) if (pixel != 255) return 29;
            return 0;
        };
        fprintf(stderr,"AluminOS: SKIA msaa-a8-clear begin samples=4\n");
        backend->assert_owner();
        auto result = check_msaa();
        if (result) {
            fprintf(stderr,"AluminOS: SKIA msaa-a8-clear failed code=%d\n",result);
            return result;
        }
        fprintf(stderr,"AluminOS: SKIA msaa-a8-clear pixels=4096 samples=4 verified=1 readback=qualification\n");
    }
    {
        NativeGpuSurfacePool pool(*backend);
        auto surface=pool.acquire({80,64});
        if(!surface)return 19;
        surface->sk_surface().getCanvas()->clear(SK_ColorBLUE);
        SkPaint paint;paint.setColor(SK_ColorRED);
        // Two complementary curved contours fill exactly the original red
        // rectangle. Their shared cubic has reversed control points, testing
        // winding/stencil and curve tessellation without a fuzzy pixel oracle.
        SkPathBuilder contours;
        contours.moveTo(8,8).lineTo(24,8)
            .cubicTo(16,16,32,24,24,32).lineTo(8,32).close();
        contours.moveTo(24,8).lineTo(40,8).lineTo(40,32).lineTo(24,32)
            .cubicTo(32,24,16,16,24,8).close();
        paint.setAntiAlias(true);
        surface->sk_surface().getCanvas()->drawPath(contours.detach(),paint);
        Optional<aluminos_nvk_published_image> publication;
#ifdef ALUMINOS_CURRENT_BROWSER
        // The ordinary native scene receiver now consumes the same lease as
        // the browser presentation, including final scanout and GPU retirement.
        unsigned scene_releases = 0;
        AluminOS::NativeGpuPresentation presentation(*backend,
            [&](AluminOS::NativeGpuPresentation::Frame const& frame) {
                publication = frame.image;
                return true;
            }, [](auto) { }, [&] {
                if (publication.has_value()) {
                    auto image = publication.release_value();
                    image.release(image.owner);
                }
            });
        presentation.set_release_callback([&](auto context, i32 bitmap) {
            VERIFY(context == Web::CompositorContextId { 1 } && bitmap == 1);
            VERIFY(++scene_releases == 1);
            publication.clear();
        });
        ScopeGuard stop_presentation = [&] { presentation.shutdown(); };
        Vector<NonnullRefPtr<Gfx::PaintingSurface>> surfaces;
        surfaces.append(*surface);
        presentation.allocate(Web::CompositorContextId { 1 }, { 1 }, move(surfaces));
        presentation.present(Web::CompositorContextId { 1 }, {0, 0, 80, 64}, {0, 0, 80, 64}, 1, 1.0);
#else
        publication = backend->publish(*surface);
#endif
        if(!publication.has_value())return 4;
        auto image=publication.value();
        surface.clear();
        auto second=pool.acquire({80,64});
        if(!second){image.release(image.owner);return 20;}
        second->sk_surface().getCanvas()->clear(SK_ColorGREEN);
        auto held=backend->publish(*second);
        if(!held.has_value()){image.release(image.owner);return 21;}
        second.clear();
        if(pool.acquire({80,64})){image.release(image.owner);held->release(held->owner);return 22;}
        // Replacing the pool does not revoke either published old-size image.
        auto resized=pool.acquire({96,72});
        if(!resized){image.release(image.owner);held->release(held->owner);return 23;}
        auto identity=resized.ptr();resized.clear();
        auto reused=pool.acquire({96,72});
        if(reused.ptr()!=identity){image.release(image.owner);held->release(held->owner);return 24;}
        reused.clear();
        auto result=bounded_poll([&]{return image.poll_ready(image.owner);});
        if(result!=VK_SUCCESS){image.release(image.owner);held->release(held->owner);return 7;}
        // The original 80x64 image must still match after the pool resize.
        int verified=receive(receiver_owner,&image,native.format);
        result=bounded_poll([&]{return held->poll_ready(held->owner);});
        held->release(held->owner);
        if(verified!=0)return verified;
        if(result!=VK_SUCCESS)return 25;
        if(backend->publication_count()!=0)return 15;
#ifdef ALUMINOS_CURRENT_BROWSER
        if(scene_releases!=1)return 87;
        fprintf(stderr,"current-gpu-import: native-presentation=leased consumer=scene final-scanout=verified release=after-consumer\n");
#endif
        pool.clear();
    }
    backend.clear();
    if(allocator->totalAllocatedAndUsedMemory().first)return 16;
#ifdef ALUMINOS_CURRENT_BROWSER
    constexpr char const* extra = " native-backing=retained native-presentation=leased";
#else
    constexpr char const* extra = "";
#endif
    fprintf(stderr,"AluminOS: SKIA backend=ganesh-vulkan version=148 pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize%s\n", extra);
    return 0;
}
