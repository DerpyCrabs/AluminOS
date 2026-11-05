// SPDX-License-Identifier: MIT
#include "NativeSkiaBackend.h"
#include "nvk_native_video.h"
#include <AluminOSNativeRuntime/NativeVulkanVideoImage.h>
#include <Compositor/VideoFrameSkia.h>
#include <LibMediaCodecs/VideoSurface.h>
#include <core/SkCanvas.h>
#include <core/SkImage.h>
#include <core/SkSurface.h>
#include <gpu/ganesh/SkSurfaceGanesh.h>
#include <stdio.h>

namespace {
struct State { NativeSkiaBackend& backend; VkDevice device; char const* decoder; };
bool sample(void* opaque, aluminos_nvk_video_image const* image) {
        auto& state = *static_cast<State*>(opaque);
        struct Lease final : AluminOS::NativeVideoSurface {
            Lease(AluminOS::NativeVulkanVideoImage image, unsigned& released)
                : NativeVideoSurface(1,{128,128}), image(image), released(released) { }
            ~Lease() override { ++released; }
            AluminOS::NativeVulkanVideoImage const* vulkan_image() const override { return &image; }
            AluminOS::NativeVulkanVideoImage image;
            unsigned& released;
        };
        unsigned released=0;
        RefPtr<Media::VideoSurface> surface = MUST(Media::VideoSurface::create_from_native(adopt_ref(*new Lease(
            {state.device,image->image,image->memory,image->allocation_size,image->format,image->features,image->usage},released))));
        Media::CodingIndependentCodePoints cicp {Media::ColorPrimaries::BT709,Media::TransferCharacteristics::SRGB,
            Media::MatrixCoefficients::BT601,Media::VideoFullRangeFlag::Studio};
        // Container and bitstream may both omit CICP. That must still import
        // through the GPU; a CPU fallback cannot read a native surface.
        auto untagged = Compositor::sk_image_from_video_surface(*surface,{},state.backend);
        if (!untagged) {fprintf(stderr,"SKIA untagged NV12 import failed\n");return false;}
        untagged.reset();
        auto sampled = Compositor::sk_image_from_video_surface(*surface,cicp,state.backend);
        surface = nullptr;
        if (!sampled || released) {fprintf(stderr,"SKIA NV12 import failed released=%u\n",released);return false;}
        auto info=SkImageInfo::Make(128,128,kRGBA_8888_SkColorType,kPremul_SkAlphaType);
        auto target=SkSurfaces::RenderTarget(state.backend.sk_context(),skgpu::Budgeted::kNo,info);
        if (!target) {
            sampled.reset();
            state.backend.sk_context()->flushAndSubmit(GrSyncCpu::kYes);
            state.backend.sk_context()->freeGpuResources();
            return false;
        }
        target->getCanvas()->drawImage(sampled,0,0);
        sampled.reset();
        unsigned char pixels[128*128*4];
        bool ok=target->readPixels(info,pixels,128*4,0,0);
        if (ok) for(unsigned i=0;i<sizeof(pixels);i+=4) {
            if(pixels[i]<250 || pixels[i+1]>3 || pixels[i+2]>3 || pixels[i+3]!=255) {
                fprintf(stderr,"SKIA NV12 pixel=%u rgba=%u,%u,%u,%u\n",i/4,pixels[i],pixels[i+1],pixels[i+2],pixels[i+3]);
                ok=false;break;
            }
        }
        target.reset();
        state.backend.sk_context()->flushAndSubmit(GrSyncCpu::kYes);
        state.backend.sk_context()->freeGpuResources();
        state.backend.sk_context()->checkAsyncWorkCompletion();
        if(released!=1) {fprintf(stderr,"SKIA NV12 retained leases=%u\n",1-released);return false;}
        if(ok) fprintf(stderr,"AluminOS: SKIA video decode=%s sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released\n",state.decoder);
        return ok;
}
}

bool current_native_sample_video_image(NativeSkiaBackend& backend,VkDevice device,aluminos_nvk_video_image const& image,char const* decoder)
{
    State state {backend,device,decoder};
    return sample(&state,&image);
}

int current_native_video_sampling_probe(NativeSkiaBackend& backend, aluminos_skia_context const& native)
{
    State state {backend,native.device,"nvdec"};
    return aluminos_nvk_video_sampling_qualification(&native,sample,&state)?0:236;
}
