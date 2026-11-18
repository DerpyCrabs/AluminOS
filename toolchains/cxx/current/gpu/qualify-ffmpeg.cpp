// SPDX-License-Identifier: MIT
#include "NativeVideoCodec.h"
#include "NativeSkiaBackend.h"
#include "NativeVideoFramePool.h"
#include "../fixtures/EventLoop.h"
#include <AluminOSNativeRuntime/NativeVulkanVideoImage.h>
#include <LibCore/ThreadEventQueue.h>
#include "nvk_native_video.h"
#include "../fixtures/h264-red-annexb.h"
#include <AK/ScopeGuard.h>
#include <stdio.h>
extern "C" {
#include <libavutil/hwcontext_vulkan.h>
}
bool current_native_sample_video_image(NativeSkiaBackend&,VkDevice,aluminos_nvk_video_image const&,char const*);

int current_native_ffmpeg_video_probe(NativeSkiaBackend& backend,aluminos_skia_context const& native)
{
    auto codec_or_error=AluminOS::NativeVideoCodec::create(native);
    if(codec_or_error.is_error()){fprintf(stderr,"Native FFmpeg create failed\n");return 237;}
    OwnPtr<AluminOS::NativeVideoCodec> codec=codec_or_error.release_value();
    int result=codec->send(h264_red_annexb,0);
    if(result<0){fprintf(stderr,"Native FFmpeg send=%d\n",result);return 238;}
    result=codec->end();
    if(result<0){fprintf(stderr,"Native FFmpeg end=%d\n",result);return 239;}
    AVFrame* frame=av_frame_alloc();if(!frame)return 240;
    ScopeGuard free_frame=[&]{av_frame_free(&frame);};
    result=codec->receive(frame);
    if(result<0 || frame->format!=AV_PIX_FMT_VULKAN || frame->width!=128 || frame->height!=128 || !frame->hw_frames_ctx) {
        fprintf(stderr,"Native FFmpeg receive=%d format=%d extent=%dx%d\n",result,frame->format,frame->width,frame->height);return 241;
    }
    auto& frames=*reinterpret_cast<AVHWFramesContext*>(frame->hw_frames_ctx->data);
    auto& layout=*static_cast<AVVulkanFramesContext*>(frames.hwctx);
    auto& image=*reinterpret_cast<AVVkFrame*>(frame->data[0]);
    if(layout.format[0]!=VK_FORMAT_G8_B8R8_2PLANE_420_UNORM || image.img[1]
        || image.queue_family[0]!=VK_QUEUE_FAMILY_IGNORED || image.tiling!=VK_IMAGE_TILING_OPTIMAL)return 242;
#define LOAD(name) auto name=reinterpret_cast<PFN_vk##name>(native.device_proc(native.device,"vk" #name));if(!name)return 243
    LOAD(CreateCommandPool);LOAD(DestroyCommandPool);LOAD(AllocateCommandBuffers);
    LOAD(BeginCommandBuffer);LOAD(EndCommandBuffer);LOAD(CmdPipelineBarrier2KHR);
    LOAD(CreateFence);LOAD(DestroyFence);LOAD(WaitForFences);LOAD(QueueSubmit2KHR);LOAD(DeviceWaitIdle);
#undef LOAD
    VkCommandPool pool=VK_NULL_HANDLE;VkFence fence=VK_NULL_HANDLE;
    VkCommandPoolCreateInfo cp{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};cp.queueFamilyIndex=0;
    if(CreateCommandPool(native.device,&cp,nullptr,&pool)!=VK_SUCCESS)return 244;
    ScopeGuard free_pool=[&]{DestroyCommandPool(native.device,pool,nullptr);};
    VkFenceCreateInfo fc{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    if(CreateFence(native.device,&fc,nullptr,&fence)!=VK_SUCCESS)return 245;
    ScopeGuard free_fence=[&]{DestroyFence(native.device,fence,nullptr);};
    bool pending=false;
    ScopeGuard settle=[&]{if(pending)DeviceWaitIdle(native.device);};
    VkCommandBuffer cmd;VkCommandBufferAllocateInfo ca{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    ca.commandPool=pool;ca.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY;ca.commandBufferCount=1;
    if(AllocateCommandBuffers(native.device,&ca,&cmd)!=VK_SUCCESS)return 246;
    VkCommandBufferBeginInfo begin{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    if(BeginCommandBuffer(cmd,&begin)!=VK_SUCCESS)return 247;
    VkImageMemoryBarrier2 barrier{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    barrier.srcStageMask=VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;barrier.srcAccessMask=VK_ACCESS_2_MEMORY_WRITE_BIT;
    barrier.dstStageMask=VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;barrier.dstAccessMask=VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
    barrier.oldLayout=image.layout[0];barrier.newLayout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    barrier.srcQueueFamilyIndex=barrier.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED;
    barrier.image=image.img[0];barrier.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1};
    VkDependencyInfo dependency{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};dependency.imageMemoryBarrierCount=1;dependency.pImageMemoryBarriers=&barrier;
    CmdPipelineBarrier2KHR(cmd,&dependency);
    if(EndCommandBuffer(cmd)!=VK_SUCCESS)return 248;
    VkSemaphoreSubmitInfo wait{VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};wait.semaphore=image.sem[0];wait.value=image.sem_value[0];wait.stageMask=VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    VkSemaphoreSubmitInfo signal=wait;signal.value++;
    VkCommandBufferSubmitInfo command{VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO};command.commandBuffer=cmd;
    VkSubmitInfo2 submit{VK_STRUCTURE_TYPE_SUBMIT_INFO_2};submit.waitSemaphoreInfoCount=1;submit.pWaitSemaphoreInfos=&wait;
    submit.signalSemaphoreInfoCount=1;submit.pSignalSemaphoreInfos=&signal;submit.commandBufferInfoCount=1;submit.pCommandBufferInfos=&command;
    if(QueueSubmit2KHR(native.queue,1,&submit,fence)!=VK_SUCCESS)return 249;
    pending=true;
    image.sem_value[0]=signal.value;image.layout[0]=barrier.newLayout;image.access[0]=VK_ACCESS_SHADER_READ_BIT;
    if(WaitForFences(native.device,1,&fence,VK_TRUE,2000000000ull)!=VK_SUCCESS)return 250;
    pending=false;
    auto properties=reinterpret_cast<PFN_vkGetPhysicalDeviceFormatProperties>(native.instance_proc(native.instance,"vkGetPhysicalDeviceFormatProperties"));
    VkFormatProperties format;properties(native.physical,layout.format[0],&format);
    aluminos_nvk_video_image sampled{image.img[0],image.mem[0],image.size[0],layout.format[0],format.optimalTilingFeatures,layout.usage};
    if(!current_native_sample_video_image(backend,native.device,sampled,"ffmpeg-nvdec"))return 251;
    install_probe_event_loop();
    Core::EventLoop loop;
    auto snapshots=adopt_ref(*new AluminOS::NativeVideoFramePool(native,Core::EventLoop::current_weak()));
    Vector<NonnullRefPtr<AluminOS::NativeVideoSurface>> leases;
    for(size_t i=0;i<AluminOS::NativeVideoFramePool::capacity;++i) {
        AVFrame* copy=av_frame_clone(frame);
        if(!copy)return 256;
        auto lease=snapshots->snapshot(copy);
        if(lease.is_error()){av_frame_free(&copy);return 257;}
        VERIFY(!copy);
        leases.append(lease.release_value());
    }
    AVFrame* excess=av_frame_clone(frame);
    if(!excess)return 258;
    auto full=snapshots->snapshot(excess);
    bool bounded=full.is_error() && full.error().code()==EAGAIN && excess;
    av_frame_free(&excess);
    if(!bounded)return 259;
    // Retained snapshots must outlive decoder teardown, including FFmpeg's
    // device feature chain, and remain valid when sampled later.
    av_frame_free(&frame);
    codec.clear();
    for(auto const& lease:leases) {
        auto const& image=*lease->vulkan_image();
        aluminos_nvk_video_image frozen{image.image,image.memory,image.allocation_size,image.format,image.format_features,image.usage};
        if(!current_native_sample_video_image(backend,native.device,frozen,"ffmpeg-snapshot"))return 260;
    }
    auto first_image=leases.first()->vulkan_image()->image;
    auto* remote_release=new NonnullRefPtr<AluminOS::NativeVideoSurface>(leases.take_last());
    pthread_t consumer;
    int started=pthread_create(&consumer,nullptr,[](void* value)->void* {
        delete static_cast<NonnullRefPtr<AluminOS::NativeVideoSurface>*>(value);
        return nullptr;
    },remote_release);
    if(started){delete remote_release;return 261;}
    if(pthread_join(consumer,nullptr))return 262;
    Core::ThreadEventQueue::current().process();
    leases.clear();
    auto reopened=AluminOS::NativeVideoCodec::create(native);
    if(reopened.is_error())return 263;
    codec=reopened.release_value();
    if(codec->send(h264_red_annexb,1)<0 || codec->end()<0)return 264;
    frame=av_frame_alloc();
    if(!frame || codec->receive(frame)<0)return 265;
    auto reused=snapshots->snapshot(frame);
    if(reused.is_error() || reused.value()->vulkan_image()->image!=first_image)return 266;
    fprintf(stderr,"AluminOS: SKIA video snapshots=8 bounded=1 decoder-close=survived reuse=1 cross-thread-release=1 cpu-upload=0 copy-submit-wait=0\n");
    return 0;
}
