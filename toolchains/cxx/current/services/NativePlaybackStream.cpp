#include "NativeDiagnostic.h"
// SPDX-License-Identifier: MIT
#include "NativePlaybackStream.h"
#include "NativeAudioDrain.h"
#include <AK/ConditionVariable.h>
#include <AK/Atomic.h>
#include <AK/Math.h>
#include <AK/Mutex.h>
#include <AK/ScopeGuard.h>
#include <AK/Vector.h>
#include <AudioServer/PlatformAudio.h>
#include <LibCore/EventLoop.h>
#include <LibThreading/Thread.h>
#include <stdio.h>

namespace AluminOS {
static NativeAudioBackend const* backend;
static NativeAudioBackend const* usb_backend;
static NativeAudioBackend const* virtio_backend;
static bool diagnostic_controls;
static Mutex diagnostic_mutex;
static RefPtr<Audio::PlaybackStream> diagnostic_stream;
void install_native_audio_backend(NativeAudioBackend const* value, NativeAudioBackend const* usb, NativeAudioBackend const* virtio, bool controls)
{
    backend = value;
    usb_backend = usb;
    virtio_backend = virtio;
    diagnostic_controls = controls;
}
// Owned by the engine loop that handles diagnostic keys and shutdown.
static RefPtr<Audio::PlaybackStream> diagnostic_tone;
static uint32_t tone_control(uint32_t);
void stop_diagnostic_tone()
{
    diagnostic_tone.clear();
}
extern "C" uint32_t aluminos_audio_diagnostic_control(uint32_t action)
{
    if (action >= 3) return diagnostic_controls ? tone_control(action) : 2;
    RefPtr<Audio::PlaybackStream> stream;
    {
        MutexLocker lock(diagnostic_mutex);
        if (!diagnostic_stream) return 2;
        if (action == 2) swap(stream, diagnostic_stream);
        else stream = diagnostic_stream;
    }
    if (action == 2) {
        native_diagnostic("AUDIO-CONTROL released\n");
        return 0;
    }
    if (action != 1) return 3;
    native_diagnostic("AUDIO-CONTROL discard-request\n");
    stream->discard_buffer_and_suspend()
        ->when_resolved([] { native_diagnostic("AUDIO-CONTROL discard-resolved\n"); })
        .when_rejected([](auto&&) { native_diagnostic("AUDIO-CONTROL discard-rejected\n"); });
    return 0;
}
static NativeAudioBackend const* selected_backend()
{
    if (usb_backend && usb_backend->home() >= 0) return usb_backend;
    if (virtio_backend && virtio_backend->home() >= 0 && (!backend || backend->home() < 0)) return virtio_backend;
    return backend;
}
Audio::AudioDeviceEnumeration native_audio_devices()
{
    Audio::AudioDeviceEnumeration devices;
    auto* selected = selected_backend();
    if (!selected || selected->home() < 0) return devices;
    if (selected == virtio_backend)
        devices.outputs.append({ "native-virtio-audio", "VirtIO audio", "native-virtio-audio", 48000, 2, true });
    else if (selected == usb_backend)
        devices.outputs.append({ "native-usb-audio", "USB audio", "native-usb-audio", 48000, 2, true });
    else
        devices.outputs.append({ "native-display-audio", "Display audio", "native-display-audio", 48000, 2, true });
    return devices;
}

// Each worker owns a mixer input and its playback clock.
class NativePlaybackStream final : public Audio::PlaybackStream {
    enum class WorkerPhase : unsigned { Starting, Commands, Control, Completion, IdleWait, Clock, Callback, Submit, TimedWait, Closing, Exited };
    using Promise = Core::ThreadedPromise<void>;
    enum class Operation { Resume, Drain, Discard, Volume };
    struct Command { Operation operation; NonnullRefPtr<Promise> promise; double volume; };
    struct Notification final : AtomicRefCounted<Notification> {
        NativePlaybackStream* stream { nullptr }; // Creating loop only.
    };
public:
    NativePlaybackStream(NativeAudioBackend const& api, AudioDataRequestCallback callback)
        : m_api(api), m_callback(move(callback)), m_loop(Core::EventLoop::current())
        , m_notification(adopt_ref(*new Notification))
    {
        m_notification->stream = this;
    }
    bool start(Audio::OutputState initial)
    {
        auto home = m_api.home();
        size_t previous;
        if (home < 0 || m_api.creation_home(static_cast<size_t>(home), &previous)) return false;
        {
            ScopeGuard restore_creation = [&] {
                size_t ignored;
                VERIFY(m_api.creation_home(previous, &ignored) == 0);
            };
            m_playing = initial == Audio::OutputState::Playing;
            m_thread = Threading::Thread::construct("Native Audio"sv, [this] { return run(); });
            m_thread->start();
        }
        MutexLocker lock(m_mutex);
        while (!m_ready) m_wake.wait();
        return !m_failed;
    }
    ~NativePlaybackStream() override
    {
        m_notification->stream = nullptr;
        { MutexLocker lock(m_mutex); m_stopping = true; m_wake.signal(); }
        AluminOS::native_diagnostic( "native-audio teardown worker-join start phase=%u\n", static_cast<unsigned>(m_phase.load()));
        if (m_thread) VERIFY(!m_thread->join().is_error());
        AluminOS::native_diagnostic( "native-audio teardown worker-join done\n");
    }
    Audio::SampleSpecification sample_specification() const override { return { 48000, Audio::ChannelMap::stereo() }; }
    StringView name() const override { return "AluminOS native audio"sv; }
    NonnullRefPtr<Promise> resume() override { return command(Operation::Resume); }
    NonnullRefPtr<Promise> drain_buffer_and_suspend() override { return command(Operation::Drain); }
    NonnullRefPtr<Promise> discard_buffer_and_suspend() override { return command(Operation::Discard); }
    NonnullRefPtr<Promise> set_volume(double volume) override { return command(Operation::Volume, volume); }
    void notify_data_available() override { MutexLocker lock(m_mutex); m_wake.signal(); }
    void set_on_output_lost(Function<void()> callback) override { m_on_output_lost = move(callback); }
private:
    void complete(NonnullRefPtr<Promise> promise, bool success)
    {
        // Never spin the device worker waiting for a promise handler, or run a
        // caller's continuation under the device mutex / on the audio thread.
        m_loop.deferred_invoke([promise = move(promise), success] {
            if (success) promise->resolve();
            else promise->reject(Error::from_string_literal("Native audio device unavailable"));
        });
    }
    NonnullRefPtr<Promise> command(Operation operation, double volume = 1)
    {
        auto promise = Promise::create();
        {
            MutexLocker lock(m_mutex);
            if (!m_failed && !m_stopping) {
                m_commands.append({ operation, promise, volume });
                m_wake.signal();
                return promise;
            }
        }
        complete(promise, false);
        return promise;
    }
    bool open_lease()
    {
        m_token = m_api.open();
        if (!m_token) return false;
        m_geometry = m_api.clock(m_token);
        return m_geometry.status == 1 && m_geometry.period_frames && m_geometry.period_frames <= 48000
            && m_geometry.buffer_frames >= (m_api.completion_clock ? 1 : 2) * m_geometry.period_frames;
    }
    bool begin()
    {
        if (m_running) return true;
        if (!open_lease()) return false;
        m_float.resize(m_geometry.period_frames * 2);
        m_pcm.resize(m_geometry.period_frames * 2);
        if (m_api.set_level(m_token, m_gain, m_gain == 0) || m_api.begin(m_token)) return false;
        m_running = true;
        m_last_data = 0;
        return true;
    }
    bool end()
    {
        if (!m_running) return true;
        if (m_api.close(m_token)) return false;
        m_token = 0;
        m_running = false;
        m_period_staged = false;
        m_staged_data_frames = 0;
        m_last_data = 0;
        return true;
    }
    void finish_drains(bool success)
    {
        for (auto& promise : m_drains) complete(promise, success);
        m_drains.clear();
    }
    bool controls(Vector<Command> commands)
    {
        bool healthy = true;
        for (auto& command : commands) {
            if (!healthy) { complete(command.promise, false); continue; }
            switch (command.operation) {
            case Operation::Resume:
                finish_drains(true);
                healthy = begin();
                m_playing = healthy;
                break;
            case Operation::Drain:
                m_playing = false;
                m_drains.append(command.promise);
                continue;
            case Operation::Discard:
                m_playing = false;
                healthy = end();
                finish_drains(healthy);
                break;
            case Operation::Volume:
                m_gain = isfinite(command.volume) ? static_cast<u8>(clamp(command.volume, 0.0, 1.0) * 100 + 0.5) : 0;
                if (m_running) healthy = m_api.set_level(m_token, m_gain, m_gain == 0) == 0;
                break;
            }
            complete(command.promise, healthy);
        }
        return healthy;
    }
    intptr_t run()
    {
        bool healthy;
        if (m_playing) {
            healthy = begin();
        } else {
            // Suspended tabs probe availability without retaining the device.
            healthy = open_lease() && m_api.close(m_token) == 0;
            if (healthy) m_token = 0;
        }
        { MutexLocker lock(m_mutex); m_failed = !healthy; m_ready = true; m_wake.broadcast(); }
        while (healthy) {
            m_phase.store(WorkerPhase::Commands);
            Vector<Command> commands;
            {
                MutexLocker lock(m_mutex);
                if (m_stopping) break;
                commands = move(m_commands);
            }
            m_phase.store(WorkerPhase::Control);
            healthy = controls(move(commands));
            if (!healthy) break;
            if (!m_running) {
                m_phase.store(WorkerPhase::Completion);
                finish_drains(true);
                MutexLocker lock(m_mutex);
                m_phase.store(WorkerPhase::IdleWait);
                if (!m_stopping && m_commands.is_empty()) m_wake.wait();
                continue;
            }
            m_phase.store(WorkerPhase::Clock);
            auto clock = m_api.clock(m_token);
            if (clock.status || clock.period_frames != m_geometry.period_frames || clock.buffer_frames != m_geometry.buffer_frames
                || clock.next_frame < clock.played_frames || (!m_api.completion_clock && clock.next_frame < clock.buffer_frames)) { healthy = false; break; }
            if (!m_playing && !m_period_staged && native_audio_drain_ready(clock.played_frames, clock.next_frame, m_last_data, m_api.drain_padding_frames, m_api.completion_clock)) {
                healthy = end();
                finish_drains(healthy);
                continue;
            }
            // A queued drain submits only its bounded silence tail, then waits
            // for every admitted period. Refilling forever would never empty it.
            if (clock.writable && (m_period_staged || m_playing || !m_api.completion_clock
                    || !native_audio_drain_complete(clock.next_frame, m_last_data, m_api.drain_padding_frames))) {
                if (!m_period_staged) {
                    m_pcm.span().fill(0);
                    m_staged_data_frames = 0;
                }
                if (!m_period_staged && m_playing) {
                    m_phase.store(WorkerPhase::Callback);
                    auto at = MonotonicTime {} + AK::Duration::from_nanoseconds(clock.observed_ns)
                        + AK::Duration::from_time_units(clock.next_frame - clock.played_frames, 1, 48000);
                    auto samples = m_callback(m_float.span(), at);
                    if (samples.size() > m_float.size() || samples.size() % 2) { healthy = false; break; }
                    for (size_t i = 0; i < samples.size(); ++i) {
                        double value = samples[i];
                        m_pcm[i] = isfinite(value) ? static_cast<i16>(clamp(value, -1.0, 1.0) * 32767) : 0;
                    }
                    m_staged_data_frames = samples.size() / 2;
                }
                // Drain the device FIFO as well as the transfer ring: accepted
                // silence displaces all remaining source frames before alt zero.
                m_phase.store(WorkerPhase::Submit);
                auto status = m_api.submit(m_token, m_pcm.data(), m_pcm.size());
                if (status == 0) {
                    if (m_staged_data_frames) m_last_data = clock.next_frame + m_staged_data_frames;
                    m_period_staged = false;
                    continue;
                }
                if (status != 1) { healthy = false; break; }
                m_period_staged = true;
            }
            auto wake_frame = m_api.completion_clock ? clock.played_frames + max<u32>(1, clock.period_frames / 4)
                                                     : clock.next_frame - clock.buffer_frames + clock.period_frames;
            if (!m_playing && !m_api.completion_clock) wake_frame = min(wake_frame, m_last_data);
            auto delay = AK::Duration::from_time_units(max<u64>(1, wake_frame > clock.played_frames ? wake_frame - clock.played_frames : 1), 1, 48000);
            MutexLocker lock(m_mutex);
            m_phase.store(WorkerPhase::TimedWait);
            if (!m_stopping && m_commands.is_empty()) m_wake.wait_for(delay);
        }
        m_phase.store(WorkerPhase::Closing);
        AluminOS::native_diagnostic( "native-audio teardown worker-close token=%llu\n", static_cast<unsigned long long>(m_token));
        if (m_token && m_api.close(m_token)) healthy = false;
        finish_drains(healthy);
        Vector<Command> abandoned;
        {
            MutexLocker lock(m_mutex);
            m_failed = true;
            abandoned = move(m_commands);
        }
        for (auto& command : abandoned) complete(command.promise, false);
        if (!healthy) m_loop.deferred_invoke([notification = m_notification] {
            if (auto* stream = notification->stream; stream && stream->m_on_output_lost) stream->m_on_output_lost();
        });
        m_phase.store(WorkerPhase::Exited);
        AluminOS::native_diagnostic( "native-audio teardown worker-exit healthy=%u\n", healthy);
        return 0;
    }
    bool m_period_staged { false };
    size_t m_staged_data_frames { 0 };
    NativeAudioBackend m_api;
    Atomic<WorkerPhase> m_phase { WorkerPhase::Starting };
    AudioDataRequestCallback m_callback;
    Core::EventLoop& m_loop;
    NonnullRefPtr<Notification> m_notification;
    RefPtr<Threading::Thread> m_thread;
    Mutex m_mutex;
    ConditionVariable m_wake { m_mutex };
    Vector<Command> m_commands;
    bool m_ready { false }, m_failed { false }, m_stopping { false };
    // Worker-only after start().
    bool m_playing { false }, m_running { false };
    AluminOSAudioClock m_geometry {};
    u64 m_token { 0 }, m_last_data { 0 };
    u8 m_gain { 100 };
    Vector<float> m_float;
    Vector<i16> m_pcm;
    Vector<NonnullRefPtr<Promise>> m_drains;
    Function<void()> m_on_output_lost;
};
static uint32_t tone_control(uint32_t action)
{
    if (action == 3) {
        auto* output = selected_backend();
        if (!output || diagnostic_tone) return 2;
        // A 1 kHz in-phase square wave is distinguishable in a stereo capture
        // from the browser fixture's 440 Hz opposite-channel signal.
        auto tone = adopt_ref(*new NativePlaybackStream(*output,
            [phase = 0u](Span<float> samples, MonotonicTime) mutable -> ReadonlySpan<float> {
                for (size_t i = 0; i < samples.size(); i += 2) {
                    samples[i] = samples[i + 1] = phase < 24 ? 0.125f : -0.125f;
                    phase = (phase + 1) % 48;
                }
                return samples;
            }));
        if (!tone->start(Audio::OutputState::Playing)) return 2;
        diagnostic_tone = move(tone);
        native_diagnostic("AUDIO-MIX tone started frequency=1000 gain=100\n");
        return 0;
    }
    if (!diagnostic_tone) return 2;
    if (action == 4) {
        diagnostic_tone->set_volume(0.5)
            ->when_resolved([] { native_diagnostic("AUDIO-MIX tone gain=50\n"); })
            .when_rejected([](auto&&) { native_diagnostic("AUDIO-MIX tone gain rejected\n"); });
        return 0;
    }
    if (action == 5) {
        diagnostic_tone->drain_buffer_and_suspend()
            ->when_resolved([] {
                stop_diagnostic_tone();
                native_diagnostic("AUDIO-MIX tone joined\n");
            })
            .when_rejected([](auto&&) { native_diagnostic("AUDIO-MIX tone drain rejected\n"); });
        return 0;
    }
    return 3;
}

}
namespace Audio {
NonnullRefPtr<PlaybackStream::CreatePromise> create_platform_playback_stream(OutputState initial, u32, PlaybackStream::AudioDataRequestCallback callback)
{
    auto* backend = AluminOS::selected_backend();
    if (!backend) return PlaybackStream::CreatePromise::rejected(Error::from_string_literal("No native audio device"));
    auto stream = adopt_ref(*new AluminOS::NativePlaybackStream(*backend, move(callback)));
    if (!stream->start(initial)) return PlaybackStream::CreatePromise::rejected(Error::from_string_literal("Native audio device is unavailable or busy"));
    if (AluminOS::diagnostic_controls) {
        MutexLocker lock(AluminOS::diagnostic_mutex);
        AluminOS::diagnostic_stream = stream;
    }
    return PlaybackStream::CreatePromise::resolved(move(stream));
}
}
