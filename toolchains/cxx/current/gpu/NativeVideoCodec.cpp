// SPDX-License-Identifier: MIT
#include "NativeVideoCodec.h"
#include <AK/ScopeGuard.h>
#include <limits.h>
#include <errno.h>
#include <string.h>
#include <stdio.h>
extern "C" {
#include <libavutil/hwcontext_vulkan.h>
#include <libavutil/mem.h>
}

namespace AluminOS {
namespace {
struct DeviceFeatures {
    VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr {};
    VkPhysicalDeviceTimelineSemaphoreFeatures timeline {};
    VkPhysicalDeviceSynchronization2Features sync {};
};
}
NativeVideoCodec::NativeVideoCodec() : m_owner(pthread_self()) { }
void NativeVideoCodec::assert_owner() const { VERIFY(pthread_equal(m_owner,pthread_self())); }
NativeVideoCodec::~NativeVideoCodec()
{
    assert_owner();
    avcodec_free_context(&m_codec);
    av_buffer_unref(&m_device);
}
ErrorOr<NonnullOwnPtr<NativeVideoCodec>> NativeVideoCodec::create(aluminos_skia_context const& native,ReadonlyBytes initialization)
{
    if (!native.video_queue || !native.sampler_ycbcr || !native.instance_proc || initialization.size()>INT_MAX-AV_INPUT_BUFFER_PADDING_SIZE)
        return Error::from_string_literal("Native Vulkan video device is unavailable");
    auto owner=adopt_own(*new NativeVideoCodec);
    owner->m_device=av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_VULKAN);
    if(!owner->m_device)return Error::from_string_literal("FFmpeg Vulkan device allocation failed");
    auto& device=*reinterpret_cast<AVHWDeviceContext*>(owner->m_device->data);
    // Frames retain AVHWDeviceContext after the decoder is closed. Its pNext
    // chain must have that same lifetime, rather than pointing into the codec.
    auto* features=static_cast<DeviceFeatures*>(av_mallocz(sizeof(DeviceFeatures)));
    if(!features)return Error::from_errno(ENOMEM);
    device.user_opaque=features;
    device.free=[](AVHWDeviceContext* context){av_free(context->user_opaque);};
    auto& vk=*static_cast<AVVulkanDeviceContext*>(device.hwctx);
    vk.get_proc_addr=native.instance_proc;
    vk.inst=native.instance;vk.phys_dev=native.physical;vk.act_dev=native.device;
    static char const* extensions[]={VK_KHR_VIDEO_QUEUE_EXTENSION_NAME,VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME,
        VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME,VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME,VK_KHR_TIMELINE_SEMAPHORE_EXTENSION_NAME};
    vk.enabled_dev_extensions=extensions;vk.nb_enabled_dev_extensions=5;
    features->ycbcr.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES;
    features->ycbcr.samplerYcbcrConversion=VK_TRUE;
    features->timeline.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES;
    features->timeline.timelineSemaphore=VK_TRUE;features->timeline.pNext=&features->ycbcr;
    features->sync.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES;
    features->sync.synchronization2=VK_TRUE;features->sync.pNext=&features->timeline;
    vk.device_features.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
    vk.device_features.pNext=&features->sync;
    vk.nb_qf=2;
    vk.qf[0]={0,1,static_cast<VkQueueFlagBits>(VK_QUEUE_GRAPHICS_BIT|VK_QUEUE_COMPUTE_BIT|VK_QUEUE_TRANSFER_BIT),{}};
    vk.qf[1]={static_cast<int>(native.video_queue_family),1,VK_QUEUE_VIDEO_DECODE_BIT_KHR,VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR};
    int result=av_hwdevice_ctx_init(owner->m_device);
    if(result<0){fprintf(stderr,"Native FFmpeg device init=%d\n",result);return Error::from_string_literal("FFmpeg rejected native Vulkan device");}
    auto* decoder=avcodec_find_decoder(AV_CODEC_ID_H264);
    if(!decoder)return Error::from_string_literal("FFmpeg H264 decoder is unavailable");
    owner->m_codec=avcodec_alloc_context3(decoder);
    if(!owner->m_codec)return Error::from_string_literal("FFmpeg H264 context allocation failed");
    auto& codec=*owner->m_codec;
    codec.hw_device_ctx=av_buffer_ref(owner->m_device);
    if(!codec.hw_device_ctx)return Error::from_string_literal("FFmpeg Vulkan device reference allocation failed");
    codec.thread_count=1;codec.thread_type=0;
    codec.get_format=[](AVCodecContext* context,AVPixelFormat const* formats) {
        for(auto* format=formats;*format!=AV_PIX_FMT_NONE;++format) {
            if(*format!=AV_PIX_FMT_VULKAN)continue;
            AVBufferRef* pool=nullptr;
            int result=avcodec_get_hw_frames_parameters(context,context->hw_device_ctx,*format,&pool);
            if(result<0)return AV_PIX_FMT_NONE;
            auto& frames=*reinterpret_cast<AVHWFramesContext*>(pool->data);
            auto& vk=*static_cast<AVVulkanFramesContext*>(frames.hwctx);
            // Ganesh requires both transfer capabilities even for borrowed
            // sampled textures. Request them on the actual allocation; never
            // claim usage flags that the decoder's image does not have.
            vk.usage=static_cast<VkImageUsageFlagBits>(vk.usage|VK_IMAGE_USAGE_TRANSFER_SRC_BIT|VK_IMAGE_USAGE_TRANSFER_DST_BIT|VK_IMAGE_USAGE_SAMPLED_BIT);
            result=av_hwframe_ctx_init(pool);
            if(result<0){av_buffer_unref(&pool);return AV_PIX_FMT_NONE;}
            av_buffer_unref(&context->hw_frames_ctx);
            context->hw_frames_ctx=pool;
            return AV_PIX_FMT_VULKAN;
        }
        return AV_PIX_FMT_NONE;
    };
    if(!initialization.is_empty()) {
        codec.extradata=static_cast<uint8_t*>(av_mallocz(initialization.size()+AV_INPUT_BUFFER_PADDING_SIZE));
        if(!codec.extradata)return Error::from_string_literal("FFmpeg codec initialization allocation failed");
        memcpy(codec.extradata,initialization.data(),initialization.size());codec.extradata_size=initialization.size();
    }
    result=avcodec_open2(owner->m_codec,decoder,nullptr);
    if(result<0){fprintf(stderr,"Native FFmpeg codec open=%d\n",result);return Error::from_string_literal("FFmpeg H264 initialization failed");}
    return owner;
}
int NativeVideoCodec::send(ReadonlyBytes bytes,int64_t timestamp,ReadonlyBytes new_configuration)
{
    assert_owner();
    if(bytes.is_empty() || bytes.size()>INT_MAX || new_configuration.size()>INT_MAX-AV_INPUT_BUFFER_PADDING_SIZE)return AVERROR(EINVAL);
    AVPacket* packet=av_packet_alloc();if(!packet)return AVERROR(ENOMEM);
    ScopeGuard free=[&]{av_packet_free(&packet);};
    int result=av_new_packet(packet,bytes.size());if(result<0)return result;
    memcpy(packet->data,bytes.data(),bytes.size());packet->pts=timestamp;
    if(!new_configuration.is_empty()) {
        auto* side=av_packet_new_side_data(packet,AV_PKT_DATA_NEW_EXTRADATA,new_configuration.size());
        if(!side)return AVERROR(ENOMEM);
        memcpy(side,new_configuration.data(),new_configuration.size());
    }
    return avcodec_send_packet(m_codec,packet);
}
int NativeVideoCodec::end(){assert_owner();return avcodec_send_packet(m_codec,nullptr);}
void NativeVideoCodec::flush(){assert_owner();avcodec_flush_buffers(m_codec);}
int NativeVideoCodec::receive(AVFrame* frame){assert_owner();return avcodec_receive_frame(m_codec,frame);}
}
