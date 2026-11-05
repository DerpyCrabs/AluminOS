// SPDX-License-Identifier: MIT
#pragma once
#include "skia_native_context.h"
#include <AK/Error.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/Span.h>
#include <pthread.h>
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
}

namespace AluminOS {
// Hardware-only FFmpeg codec on the GPU owner's existing device. All calls and
// destruction belong to that owner, and returned AVFrames must be released
// before the borrowed VkDevice is destroyed. No loader or DRM device is used.
class NativeVideoCodec {
    AK_MAKE_NONCOPYABLE(NativeVideoCodec);
    AK_MAKE_NONMOVABLE(NativeVideoCodec);
public:
    AK_ALLOC_WITH_KMALLOC;
    static ErrorOr<NonnullOwnPtr<NativeVideoCodec>> create(aluminos_skia_context const&, ReadonlyBytes initialization = {});
    ~NativeVideoCodec();
    int send(ReadonlyBytes, int64_t timestamp);
    int end();
    int receive(AVFrame*);
private:
    NativeVideoCodec();
    void assert_owner() const;
    pthread_t m_owner;
    AVBufferRef* m_device { nullptr };
    AVCodecContext* m_codec { nullptr };
    VkPhysicalDeviceTimelineSemaphoreFeatures m_timeline {};
    VkPhysicalDeviceSynchronization2Features m_sync {};
    VkPhysicalDeviceSamplerYcbcrConversionFeatures m_ycbcr {};
};
}
