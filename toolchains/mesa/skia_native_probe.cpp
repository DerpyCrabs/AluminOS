/* SPDX-License-Identifier: MIT */
#include "skia_native_context.h"
#include "skia_native_allocator.h"
#include "include/core/SkCanvas.h"
#include "include/core/SkPaint.h"
#include "include/core/SkSurface.h"
#include "include/gpu/ganesh/GrDirectContext.h"
#include "include/gpu/ganesh/SkSurfaceGanesh.h"
#include "include/gpu/ganesh/vk/GrVkDirectContext.h"
#include "include/gpu/vk/VulkanBackendContext.h"
#include <cstdio>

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
    auto surface=SkSurfaces::RenderTarget(context.get(),skgpu::Budgeted::kNo,info);
    if(!surface)return 4;
    surface->getCanvas()->clear(SK_ColorBLUE);
    SkPaint paint;paint.setColor(SK_ColorRED);
    surface->getCanvas()->drawRect(SkRect::MakeXYWH(8,8,32,24),paint);
    context->flush(surface.get());context->submit(GrSyncCpu::kNo);
    // Oracle only: the eventual window publication path must not read pixels.
    uint32_t pixels[80*64]{};
    if(!surface->readPixels(info,pixels,80*4,0,0))return 5;
    for(unsigned y=0;y<64;y++)for(unsigned x=0;x<80;x++){
        uint32_t expected=(x>=8&&x<40&&y>=8&&y<32)?0xff0000ff:0xffff0000;
        if(pixels[y*80+x]!=expected){fprintf(stderr,"AluminOS: SKIA mismatch x=%u y=%u pixel=%x expected=%x\n",x,y,pixels[y*80+x],expected);return 6;}
    }
    surface.reset();context.reset();
    if(allocator->totalAllocatedAndUsedMemory().first)return 7;
    fprintf(stderr,"AluminOS: SKIA backend=ganesh-vulkan pixels=5120 verified=1 allocator-live=0 readback=diagnostic\n");
    return 0;
}
