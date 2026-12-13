// SPDX-License-Identifier: MIT
#include "NativeVideoDecoder.h"
#include "NativeVideoCodec.h"
#include "NativeVideoFramePool.h"
#include <AK/Array.h>
#include <AK/Atomic.h>
#include <AK/ConditionVariable.h>
#include <AK/Mutex.h>
#include <LibCore/EventLoop.h>
#include <LibMediaCodecs/CodedFrame.h>
#include <LibMediaCodecs/FFmpeg/VideoFramesAwaitingOutput.h>
#include <LibMediaCodecs/VideoFrame.h>
#include <LibMediaCodecs/VideoFramePool.h>
#include <LibMediaCodecs/VideoSurface.h>
#include <errno.h>
#include <stdio.h>
#include <unistd.h>

namespace AluminOS {
namespace {
using namespace Media;
// Send a lifecycle record in one console write so other CPUs cannot
// interleave output between the format conversions.
template<typename... Args>
void log_video_record(char const* format, Args... args)
{
    char line[160];
    int length = snprintf(line, sizeof(line), format, args...);
    if (length > 0 && static_cast<size_t>(length) < sizeof(line))
        (void)write(STDERR_FILENO, line, static_cast<size_t>(length));
}
struct Device {
    aluminos_skia_context native;
    NonnullRefPtr<Core::WeakEventLoopReference> loop;
    pthread_t thread;
};
Mutex device_mutex;
Optional<Device> installed_device;
Atomic<size_t> active_decoders { 0 };
DecoderError unavailable() { return DecoderError::with_description(DecoderErrorCategory::PermanentlyUnavailable, "Native video GPU owner is unavailable"sv); }
DecoderError failure(int result)
{
    auto category = result == AVERROR(EAGAIN) ? DecoderErrorCategory::NeedsMoreInput
        : result == AVERROR_EOF ? DecoderErrorCategory::EndOfStream
        : result == AVERROR(ENOMEM) ? DecoderErrorCategory::Memory : DecoderErrorCategory::Corrupted;
    return DecoderError::format(category, "Native FFmpeg decode error {}", result);
}
struct Call final : AtomicRefCounted<Call> {
    explicit Call(Function<void()> function) : work(move(function)) { }
    Mutex mutex;
    ConditionVariable condition { mutex };
    Function<void()> work;
    bool completed { false }, ran { false };
    void finish(bool success)
    {
        MutexLocker lock(mutex);
        ran = success; completed = true; condition.broadcast();
    }
};
struct Dispatch {
    AK_ALLOC_WITH_KMALLOC;
    explicit Dispatch(NonnullRefPtr<Call> value) : call(move(value)) { }
    ~Dispatch() { if (!ran) call->finish(false); }
    NonnullRefPtr<Call> call;
    bool ran { false };
};
bool on_owner(Device const& device, Function<void()> work)
{
    if (pthread_equal(device.thread, pthread_self())) { work(); return true; }
    auto loop = device.loop->take();
    if (!loop) return false;
    auto call = adopt_ref(*new Call(move(work)));
    loop->deferred_invoke([dispatch = make<Dispatch>(call)] {
        dispatch->call->work();
        dispatch->call->work = nullptr;
        dispatch->ran = true;
        dispatch->call->finish(true);
    });
    MutexLocker lock(call->mutex);
    while (!call->completed) call->condition.wait();
    return call->ran;
}
struct Callback final : AtomicRefCounted<Callback> {
    explicit Callback(Function<void()> value) : function(move(value)) { }
    Function<void()> function;
};
struct Availability final : AtomicRefCounted<Availability> {
    Mutex mutex;
    RefPtr<Callback> callback;
    void notify()
    {
        RefPtr<Callback> target;
        { MutexLocker lock(mutex); target = callback; }
        if (target) target->function();
    }
    void set(Function<void()> value)
    {
        MutexLocker lock(mutex);
        callback = value ? adopt_ref(*new Callback(move(value))) : RefPtr<Callback> {};
    }
};
// The native VideoSurface owns its pixels; the budget still uses a contents
// token so normal VideoFrameStorage/IPC backpressure stays unchanged.
class Contents final : public VideoSurfaceContents { };
class NativeVideoDecoder final : public VideoDecoder {
public:
    AK_ALLOC_WITH_KMALLOC;
    NativeVideoDecoder(Device device, CodecID codec, ReadonlyBytes initialization)
        : m_device(move(device)), m_timing(codec, initialization) { active_decoders.fetch_add(1); }
    ~NativeVideoDecoder() override
    {
        m_available->set({});
        if (m_snapshots || m_codec) VERIFY(on_owner(m_device, [this] {
            if (m_snapshots) m_snapshots->set_slot_freed_callback({});
            m_surface = nullptr;
            av_frame_free(&m_frame);
            m_codec = nullptr;
            m_snapshots = nullptr;
        }));
        log_video_record("AluminOS: VIDEO native-decoder closed frames=%zu backend=vulkan upload=0\n", m_output_frames);
        active_decoders.fetch_sub(1);
    }
    bool initialize(ReadonlyBytes data)
    {
        bool success = false;
        if (!on_owner(m_device, [&, this] {
            m_snapshots = adopt_ref(*new NativeVideoFramePool(m_device.native, m_device.loop));
            m_snapshots->set_slot_freed_callback([available = m_available] { available->notify(); });
            auto result = NativeVideoCodec::create(m_device.native, data);
            if (result.is_error()) return;
            m_codec = result.release_value();
            success = true;
        })) return false;
        return success;
    }
    void set_storage_freed_callback(Function<void()> callback) override
    {
        m_available->set(move(callback));
        m_budget->set_storage_freed_callback([available = m_available] { available->notify(); });
    }
    void set_decode_completed_callback(Function<void(DecodeCompletion)>) override { }
    bool has_any_decode_in_progress() const override { return false; }
    DecoderErrorOr<void> receive_coded_data(CodedFrame const& input, DecodeIntent intent) override
    {
        DecoderErrorOr<void> result = unavailable();
        on_owner(m_device, [&] {
            auto key = m_timing.add(input, intent);
            if (key.is_error()) { result = key.release_error(); return; }
            auto status = m_codec->send(input.data(), key.value(), input.new_codec_configuration().value_or(ReadonlyBytes {}));
            if (status < 0) { (void)m_timing.take(key.value()); result = failure(status); }
            else result = {};
        });
        return result;
    }
    void signal_end_of_stream() override
    {
        VERIFY(on_owner(m_device, [this] { m_end_status = m_codec->end(); }));
    }
    DecoderErrorOr<NonnullRefPtr<VideoFrame>> take_next_output(ColorMetadata const& container, Optional<AK::Duration>) override
    {
        DecoderErrorOr<NonnullRefPtr<VideoFrame>> result = unavailable();
        on_owner(m_device, [&] { result = take_on_owner(container); });
        return result;
    }
    void flush() override
    {
        VERIFY(on_owner(m_device, [this] {
            m_codec->flush(); m_end_status = 0;
            av_frame_free(&m_frame); m_surface = nullptr;
            m_pending.clear(); m_timing.flush();
        }));
    }
    String name() const override { return "AluminOS Vulkan H.264"_string; }
private:
    DecoderErrorOr<NonnullRefPtr<VideoFrame>> take_on_owner(ColorMetadata const& container)
    {
        if (m_end_status < 0 && m_end_status != AVERROR_EOF) return failure(m_end_status);
        while (!m_pending.has_value()) {
            if (!m_frame) m_frame = av_frame_alloc();
            if (!m_frame) return failure(AVERROR(ENOMEM));
            auto status = m_codec->receive(m_frame);
            if (status < 0) return failure(status);
            auto timing = m_timing.take(m_frame->pts);
            if (!timing.has_value() || timing->intent == DecodeIntent::Reference) { av_frame_unref(m_frame); continue; }
            m_pending = timing.release_value();
            m_size = { static_cast<u32>(m_frame->width), static_cast<u32>(m_frame->height) };
            m_color_metadata = container;
            m_color_metadata.adopt_specified_values(m_pending->high_dynamic_range_metadata);
            auto range = m_frame->color_range == AVCOL_RANGE_JPEG ? VideoFullRangeFlag::Full
                : m_frame->color_range == AVCOL_RANGE_MPEG ? VideoFullRangeFlag::Studio : VideoFullRangeFlag::Unspecified;
            m_color_metadata.cicp.adopt_specified_values({ static_cast<ColorPrimaries>(m_frame->color_primaries),
                static_cast<TransferCharacteristics>(m_frame->color_trc), static_cast<MatrixCoefficients>(m_frame->colorspace), range });
        }
        if (!m_surface) {
            auto snapshot = m_snapshots->snapshot(m_frame);
            if (snapshot.is_error()) {
                auto code = snapshot.error().code();
                return code == EAGAIN ? DecoderError::with_description(DecoderErrorCategory::TryAgain, "Native video surfaces are held by consumers"sv) : failure(AVERROR(code));
            }
            auto surface = VideoSurface::create_from_native(snapshot.release_value());
            if (surface.is_error()) return failure(AVERROR(ENOMEM));
            m_surface = surface.release_value();
        }
        auto storage = m_budget->try_hold(*m_surface, adopt_ref(*new Contents));
        if (!storage) return DecoderError::with_description(DecoderErrorCategory::TryAgain, "Native video output budget is full"sv);
        auto output = adopt_ref(*new VideoFrame(m_pending->timestamp, m_pending->duration, m_size, 8, Subsampling::yuv420(), move(m_color_metadata), storage.release_nonnull(), Optional<Gfx::AlphaType> {}));
        m_surface = nullptr; m_pending.clear();
        ++m_output_frames;
        return output;
    }
    Device m_device;
    OwnPtr<NativeVideoCodec> m_codec;
    RefPtr<NativeVideoFramePool> m_snapshots;
    RefPtr<VideoSurface> m_surface;
    AVFrame* m_frame { nullptr };
    int m_end_status { 0 };
    size_t m_output_frames { 0 };
    Media::FFmpeg::VideoFramesAwaitingOutput m_timing;
    Optional<Media::FFmpeg::VideoFramesAwaitingOutput::Frame> m_pending;
    ColorMetadata m_color_metadata;
    Gfx::Size<u32> m_size;
    NonnullRefPtr<VideoSurfaceBudget> m_budget { adopt_ref(*new VideoSurfaceBudget) };
    NonnullRefPtr<Availability> m_available { adopt_ref(*new Availability) };
};
Optional<DecoderCapabilities> capabilities(ParsedCodec const& codec)
{
    MutexLocker lock(device_mutex);
    if (!installed_device.has_value() || codec.codec_id() != CodecID::H264) return {};
    if (auto parameters = codec.h264_parameters(); parameters.has_value()) {
        auto profile = parameters->profile_idc;
        if (profile != 66 && profile != 77 && profile != 100) return {};
    }
    return DecoderCapabilities { .smooth = false, .power_efficient = true };
}
DecoderErrorOr<NonnullOwnPtr<VideoDecoder>> create(CodecID codec, ReadonlyBytes initialization)
{
    Optional<Device> device;
    { MutexLocker lock(device_mutex); device = installed_device; }
    if (!device.has_value() || codec != CodecID::H264) return unavailable();
    auto decoder = make<NativeVideoDecoder>(device.release_value(), codec, initialization);
    if (!decoder->initialize(initialization)) return unavailable();
    return NonnullOwnPtr<VideoDecoder>(move(decoder));
}
}
void install_native_video_device(aluminos_skia_context const& native)
{
    MutexLocker lock(device_mutex);
    VERIFY(!installed_device.has_value());
    if (native.video_queue && native.sampler_ycbcr)
        installed_device = Device { native, Core::EventLoop::current_weak(), pthread_self() };
}
void remove_native_video_device()
{
    MutexLocker lock(device_mutex);
    VERIFY(active_decoders.load() == 0);
    VERIFY(NativeVideoFramePool::live_pools() == 0);
    VERIFY(NativeVideoFramePool::live_snapshot_bytes() == 0);
    if (installed_device.has_value())
        log_video_record("AluminOS: VIDEO device retired decoders=%zu pools=%zu snapshot-bytes=%llu\n",
            active_decoders.load(), NativeVideoFramePool::live_pools(),
            static_cast<unsigned long long>(NativeVideoFramePool::live_snapshot_bytes()));
    installed_device.clear();
}
ReadonlySpan<Media::VideoDecoderRegistration> native_video_decoders()
{
    static Array const registrations { Media::VideoDecoderRegistration { capabilities, create } };
    return registrations;
}
}
