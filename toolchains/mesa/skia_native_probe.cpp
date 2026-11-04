/* SPDX-License-Identifier: MIT */
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "NativeSkiaBackend.h"
#include "NativeGpuSurfacePool.h"
#include "include/core/SkCanvas.h"
#include "include/core/SkPaint.h"
#include "include/core/SkSurface.h"
#include <LibGfx/Bitmap.h>
#include <core/SkPixmap.h>
#include <cstdio>
#include <ctime>
#include <sched.h>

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
    {
        auto cpu=Gfx::PaintingSurface::create_with_size(nullptr,Gfx::IntSize{2,2},Gfx::BitmapFormat::RGBA8888,Gfx::AlphaType::Premultiplied);
        cpu->sk_surface().getCanvas()->clear(SK_ColorGREEN);
        SkPixmap pixels;
        if(!cpu->sk_surface().peekPixels(&pixels) || *pixels.addr32(1,1)!=0xff00ff00 || backend->publish(cpu).has_value())return 17;
        if(backend->publication_count()!=0)return 18;
    }
    {
        NativeGpuSurfacePool pool(*backend);
        auto surface=pool.acquire({80,64});
        if(!surface)return 19;
        surface->sk_surface().getCanvas()->clear(SK_ColorBLUE);
        SkPaint paint;paint.setColor(SK_ColorRED);
        surface->sk_surface().getCanvas()->drawRect(SkRect::MakeXYWH(8,8,32,24),paint);
        backend->flush_and_submit(&surface->sk_surface());
        auto publication=backend->publish(*surface);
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
        pool.clear();
    }
    backend.clear();
    if(allocator->totalAllocatedAndUsedMemory().first)return 16;
    fprintf(stderr,"AluminOS: SKIA backend=ganesh-vulkan pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize\n");
    return 0;
}
