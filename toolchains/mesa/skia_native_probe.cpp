/* SPDX-License-Identifier: MIT */
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "skia_native_allocator.h"
#include "include/core/SkCanvas.h"
#include "include/core/SkPaint.h"
#include "include/core/SkSurface.h"
#include "include/gpu/ganesh/GrDirectContext.h"
#include "include/gpu/ganesh/SkSurfaceGanesh.h"
#include "include/gpu/ganesh/vk/GrVkDirectContext.h"
#include "include/gpu/vk/VulkanBackendContext.h"
#include "include/gpu/ganesh/vk/GrVkBackendSurface.h"
#include "include/gpu/ganesh/GrBackendSurface.h"
#include "include/gpu/ganesh/vk/GrVkTypes.h"
#include "include/gpu/vk/VulkanMutableTextureState.h"
#include <cstdio>
#include <memory>
#include <vector>
#include <ctime>
#include <sched.h>

namespace {
unsigned released_images;
struct Publication {
    sk_sp<GrDirectContext> context;
    sk_sp<SkSurface> surface;
    std::shared_ptr<bool> finished=std::make_shared<bool>(false);
    static void finished_proc(void* p) {
        std::unique_ptr<std::shared_ptr<bool>> state(static_cast<std::shared_ptr<bool>*>(p));
        **state=true;
    }
    static VkResult poll(void* p) {
        auto& image=*static_cast<Publication*>(p);
        image.context->checkAsyncWorkCompletion();
        if(image.context->abandoned())return VK_ERROR_DEVICE_LOST;
        return *image.finished ? VK_SUCCESS : VK_NOT_READY;
    }
    static void release(void* p) { delete static_cast<Publication*>(p);++released_images; }
};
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


extern "C" int aluminos_skia_qualify(aluminos_nvk_scene* scene) {
    aluminos_skia_context native{};
    if (aluminos_nvk_scene_skia_context(scene,&native)!=VK_SUCCESS) return 1;
    auto properties=reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(native.instance_proc(native.instance,"vkGetPhysicalDeviceMemoryProperties"));
    if(!properties||!native.device_proc)return 2;
    VkPhysicalDeviceMemoryProperties heaps{};properties(native.physical,&heaps);
    auto allocator=sk_make_sp<AluminOSSkiaAllocator>(native.device,heaps,native.device_proc);
    skgpu::VulkanBackendContext backend;
    backend.fInstance=native.instance;backend.fPhysicalDevice=native.physical;
    backend.fDevice=native.device;backend.fQueue=native.queue;
    backend.fGraphicsQueueIndex=0;backend.fMaxAPIVersion=VK_API_VERSION_1_1;
    backend.fMemoryAllocator=allocator;
    backend.fGetProc=[native](const char* name,VkInstance instance,VkDevice device){
        auto result=device ? native.device_proc(device,name) : native.instance_proc(instance,name);
        if(!result)fprintf(stderr,"AluminOS: SKIA unavailable-proc=%s device=%u\n",name,device!=VK_NULL_HANDLE);
        return result;
    };
    auto context=GrDirectContexts::MakeVulkan(backend);
    if(!context){fprintf(stderr,"AluminOS: SKIA context creation failed\n");return 3;}
    auto info=SkImageInfo::Make(80,64,kRGBA_8888_SkColorType,kPremul_SkAlphaType);
    auto surface=SkSurfaces::RenderTarget(context.get(),skgpu::Budgeted::kNo,info,0,kTopLeft_GrSurfaceOrigin,nullptr);
    if(!surface)return 4;
    surface->getCanvas()->clear(SK_ColorBLUE);
    SkPaint paint;paint.setColor(SK_ColorRED);
    surface->getCanvas()->drawRect(SkRect::MakeXYWH(8,8,32,24),paint);
    // Exclusive publication: no producer writes until the compositor releases it.
    auto publication=std::make_unique<Publication>();
    publication->context=context;publication->surface=surface;
    auto texture=SkSurfaces::GetBackendTexture(surface.get(),SkSurfaces::BackendHandleAccess::kFlushRead);
    auto state=skgpu::MutableTextureStates::MakeVulkan(VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,0);
    GrFlushInfo flush{};flush.fFinishedProc=Publication::finished_proc;flush.fFinishedContext=new std::shared_ptr<bool>(publication->finished);
    context->flush(surface.get(),flush,&state);
    if(!context->submit(GrSyncCpu::kNo))return 5;
    GrVkImageInfo vk_image{};
    if(!GrBackendTextures::GetVkImageInfo(texture,&vk_image))return 6;
    aluminos_nvk_published_image image{vk_image.fImage,vk_image.fFormat,80,64,publication.get(),Publication::poll,Publication::release};
    aluminos_nvk_surface* imported=nullptr;
    auto result=bounded_poll([&]{return aluminos_nvk_scene_import(scene,&image,&imported);});
    if(result!=VK_SUCCESS){fprintf(stderr,"AluminOS: SKIA import failed=%d\n",result);return 7;}
    publication.release();surface.reset();
    const auto previous_releases=released_images;
    if(native.width<128||native.height<96)return 8;
    std::vector<uint32_t> pixels(size_t(native.width)*native.height);
    // Reuse one borrowed image in two compositions; no texture upload or Skia readPixels.
    for(unsigned frame=0;frame<2;frame++){
        if(aluminos_nvk_scene_begin(scene)!=VK_SUCCESS)return 9;
        unsigned left=frame?40:0;
        aluminos_nvk_scene_draw draw{imported,left,0,80,64,0,0,{1,1,1,1}};
        if(aluminos_nvk_scene_submit(scene,&draw,1)!=VK_SUCCESS)return 10;
        if(aluminos_nvk_scene_release(scene,imported)==VK_SUCCESS||released_images!=previous_releases)return 11;
        uint64_t stamp=0;
        if(bounded_poll([&]{return aluminos_nvk_scene_poll(scene,&stamp);})!=VK_SUCCESS)return 12;
        // Only the final scanout is read back, exclusively as the qualification oracle.
        if(aluminos_nvk_scene_readback(scene,pixels.data(),pixels.size()*4,size_t(native.width)*4)!=VK_SUCCESS)return 13;
        for(unsigned y=0;y<96;y++)for(unsigned x=0;x<128;x++){
            uint32_t expected=0;
            if(x>=left&&x<left+80&&y<64){
                bool red=x>=left+8&&x<left+40&&y>=8&&y<32;
                bool bgra=native.format==VK_FORMAT_B8G8R8A8_UNORM;
                expected=red!=bgra?0xff0000ff:0xffff0000;
            }
            if(pixels[size_t(y)*native.width+x]!=expected){
                fprintf(stderr,"AluminOS: SKIA composite mismatch frame=%u x=%u y=%u pixel=%x expected=%x\n",frame,x,y,pixels[size_t(y)*native.width+x],expected);return 14;
            }
        }
    }
    if(aluminos_nvk_scene_release(scene,imported)!=VK_SUCCESS||released_images!=previous_releases+1)return 15;
    context.reset();
    if(allocator->totalAllocatedAndUsedMemory().first)return 16;
    fprintf(stderr,"AluminOS: SKIA backend=ganesh-vulkan pixels=24576 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=2 uploads=0 releases=1\n");
    return 0;
}
