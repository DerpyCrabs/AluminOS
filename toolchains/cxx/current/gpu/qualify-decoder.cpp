// SPDX-License-Identifier: MIT
#include "NativeVideoDecoder.h"
#include "NativeVideoFramePool.h"
#include "NativeSkiaBackend.h"
#include "nvk_native_video.h"
#include "../fixtures/EventLoop.h"
#include "../fixtures/h264-red-annexb.h"
#include <AluminOSNativeRuntime/NativeVulkanVideoImage.h>
#include <AK/Atomic.h>
#include <AK/ScopeGuard.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibMediaCodecs/CodedFrame.h>
#include <LibMediaCodecs/VideoFrame.h>
#include <LibMediaCodecs/VideoSurface.h>
#include <stdio.h>

bool current_native_sample_video_image(NativeSkiaBackend&, VkDevice, aluminos_nvk_video_image const&, char const*);
int current_native_decoder_probe(NativeSkiaBackend& backend, aluminos_skia_context const& native)
{
    install_probe_event_loop();
    Core::EventLoop loop;
    AluminOS::install_native_video_device(native);
    ScopeGuard uninstall = [] { AluminOS::remove_native_video_device(); };
    struct Work {
        RefPtr<Core::WeakEventLoopReference> owner;
        AK::Atomic<bool> done { false };
        AK::Atomic<unsigned> freed { 0 };
        int error { 0 };
        Vector<NonnullRefPtr<Media::VideoFrame>> frames;
    } work;
    work.owner = Core::EventLoop::current_weak();
    ScopeGuard clear = [&] { work.frames.clear(); Core::ThreadEventQueue::current().process(); };
    pthread_t worker;
    int started = pthread_create(&worker, nullptr, [](void* opaque) -> void* {
        auto& work = *static_cast<Work*>(opaque);
        ScopeGuard complete = [&] {
            work.done.store(true, AK::MemoryOrder::memory_order_release);
            auto loop = work.owner->take();
            VERIFY(loop);
            loop->deferred_invoke([] { });
        };
        auto registration = AluminOS::native_video_decoders()[0];
        if (!registration.capabilities(Media::ParsedCodec(Media::CodecID::H264)).has_value()) { work.error = 270; return nullptr; }
        auto created = registration.create(Media::CodecID::H264, {}, Media::DecoderLatency::Default);
        if (created.is_error()) { work.error = 271; return nullptr; }
        auto decoder = created.release_value();
        decoder->set_storage_freed_callback([&] { work.freed.fetch_add(1); });
        Media::CodingIndependentCodePoints cicp { Media::ColorPrimaries::BT709, Media::TransferCharacteristics::SRGB,
            Media::MatrixCoefficients::BT601, Media::VideoFullRangeFlag::Studio };
        for (unsigned i = 0; i < 9; ++i) {
            // Seeking discards codec state while earlier presented frames remain held.
            decoder->flush();
            auto time = AK::Duration::from_milliseconds(i * 40);
            Media::CodedFrame input(Media::CodecID::H264, time, time, AK::Duration::from_milliseconds(40),
                Media::FrameFlags::Keyframe, MUST(AK::FixedArray<u8>::create(ReadonlyBytes(h264_red_annexb))));
            if (decoder->receive_coded_data(input, Media::DecodeIntent::Output).is_error()) { work.error = 272; return nullptr; }
            decoder->signal_end_of_stream();
            auto frame = decoder->take_next_output(Media::ColorMetadata { .cicp = cicp });
            if (i == 8) {
                if (!frame.is_error() || frame.error().category() != Media::DecoderErrorCategory::TryAgain) { work.error = 273; return nullptr; }
                (void)work.frames.take_last();
                frame = decoder->take_next_output(Media::ColorMetadata { .cicp = cicp });
            }
            if (frame.is_error() || frame.value()->timestamp() != time || !frame.value()->surface()) { work.error = 274; return nullptr; }
            work.frames.append(frame.release_value());
        }
        if (!work.freed.load()) { work.error = 275; return nullptr; }
        return nullptr;
    }, &work);
    if (started) return 276;
    while (!work.done.load(AK::MemoryOrder::memory_order_acquire)) loop.pump();
    if (pthread_join(worker, nullptr)) return 277;
    if (work.error) return work.error;
    for (auto const& frame : work.frames) {
        auto const& image = *frame->surface()->native_surface().vulkan_image();
        aluminos_nvk_video_image sampled { image.image, image.memory, image.allocation_size, image.format, image.format_features, image.usage };
        if (!current_native_sample_video_image(backend, native.device, sampled, "ladybird-decoder")) return 278;
    }
    work.frames.clear();
    Core::ThreadEventQueue::current().process();
    if (AluminOS::NativeVideoFramePool::live_pools()) return 279;
    fprintf(stderr, "AluminOS: VIDEO decoder=Ladybird-native owner=dispatched frames=9 seek=8 backpressure=verified wake=verified close=retained pool=released\n");
    return 0;
}
