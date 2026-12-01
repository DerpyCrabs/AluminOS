// SPDX-License-Identifier: MIT
#include "../services/NativePlaybackStream.h"
#include <AK/Atomic.h>
#include <AudioServer/PlatformAudio.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <math.h>
#include <pthread.h>
#include <stdio.h>

namespace {
Atomic<bool> owned, running;
Atomic<unsigned> submissions, closes, begins, stops, callbacks;
Atomic<i64> expected_at;
Atomic<u64> last_data_end, stopped_at;
pthread_t owner, service;
size_t creation_placement = 19;
unsigned placements, restorations;
int32_t home() { return 3; }
int creation_home(size_t value, size_t* previous)
{
    VERIFY(pthread_equal(pthread_self(), service));
    *previous = creation_placement;
    creation_placement = value;
    if (value == 3) ++placements;
    else { VERIFY(value == 19); ++restorations; }
    return 0;
}
u64 anchor, next_frame;
constexpr u32 period = 48, capacity = 192;
void assert_owner() { VERIFY(owned.load() && pthread_equal(pthread_self(), owner)); }
u64 open_device()
{
    VERIFY(!pthread_equal(pthread_self(), service));
    if (owned.exchange(true)) return 0;
    owner = pthread_self();
    return 7;
}
u32 begin(u64 token)
{
    assert_owner(); VERIFY(token == 7 && !running.exchange(true));
    anchor = MonotonicTime::now().nanoseconds(); next_frame = capacity; last_data_end.store(0); begins.fetch_add(1); return 0;
}
AluminOSAudioClock clock(u64 token)
{
    assert_owner(); VERIFY(token == 7);
    if (!running.load()) return { 0, 0, 0, period, capacity, 0, 1 };
    auto now = static_cast<u64>(MonotonicTime::now().nanoseconds());
    auto played = min((now - anchor) * 48000 / 1000000000, next_frame - 1);
    expected_at.store(now + ((next_frame - played) * 1000000000 + 24000) / 48000);
    return { now, played, next_frame, period, capacity, played >= next_frame - capacity + period ? 1u : 0u, 0 };
}
bool busy_once = true;
unsigned callbacks_at_busy;
u32 submit(u64 token, i16 const* data, size_t count)
{
    assert_owner(); VERIFY(token == 7 && running.load() && count == period * 2);
    if (busy_once && data[0]) {
        busy_once = false;
        callbacks_at_busy = callbacks.load();
        return 1;
    }
    if (callbacks_at_busy) {
        VERIFY(callbacks_at_busy == callbacks.load());
        callbacks_at_busy = 0;
    }
    // Every callback produces this pattern, or a drain produces silence.
    if (data[0]) {
        VERIFY(data[0] == 16383 && data[1] == -16383 && data[2] == 0 && data[3] == 32767);
        last_data_end.store(next_frame + period);
    }
    else for (size_t i = 0; i < count; ++i) VERIFY(data[i] == 0);
    next_frame += period; submissions.fetch_add(1); return 0;
}
Atomic<u8> gain;
u32 set_level(u64 token, u8 percent, bool muted)
{
    assert_owner(); VERIFY(token == 7 && muted == (percent == 0));
    gain.store(percent);
    return 0;
}
u32 end(u64 token)
{
    assert_owner(); VERIFY(token == 7);
    if (running.exchange(false)) {
        stopped_at.store((MonotonicTime::now().nanoseconds() - anchor) * 48000 / 1000000000);
        stops.fetch_add(1);
    }
    return 0;
}
u32 close(u64 token)
{
    end(token); closes.fetch_add(1); owned.store(false); return 0;
}
bool await(Function<bool()> done)
{
    bool expired = false;
    auto deadline = MonotonicTime::now() + AK::Duration::from_seconds(2);
    auto timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1), [&] { expired = MonotonicTime::now() >= deadline; });
    timer->start();
    while (!done() && !expired) Core::EventLoop::current().pump();
    timer->stop(); return !expired;
}
bool control(NonnullRefPtr<Core::ThreadedPromise<void>> promise)
{
    bool finished = false, success = false;
    promise->when_resolved([&] { success = true; finished = true; })
        .when_rejected([&](Error&&) { finished = true; });
    return await([&] { return finished; }) && success;
}
}
u32 current_native_audio_probe()
{
    static AluminOS::NativeAudioBackend const api { home, creation_home, open_device, begin, clock, submit, set_level, end, close };
    service = pthread_self();
    AluminOS::install_native_audio_backend(&api);
    VERIFY(!AluminOS::native_audio_devices().outputs.is_empty());
    VERIFY(!owned.load() && closes.load() == 0 && placements == 0);
    for (unsigned lifetime = 0; lifetime < 2; ++lifetime) {
        RefPtr<Audio::PlaybackStream> stream;
        bool failed = false;
        RefPtr<Audio::PlaybackStream::CreatePromise> created = Audio::create_platform_playback_stream(Audio::OutputState::Suspended, 40,
            [](Span<float> samples, MonotonicTime at) -> ReadonlySpan<float> {
                assert_owner();
                VERIFY(at.nanoseconds() == expected_at.load());
                samples.fill(0.5f); samples[1] = -0.5f; samples[2] = NAN; samples[3] = 1.5f;
                callbacks.fetch_add(1); return samples;
            });
        created->when_resolved([&](auto& value) { stream = value; });
        created->when_rejected([&](Error&) { failed = true; });
        if (!await([&] { return stream || failed; }) || failed || owned.load() || running.load()) return 270;
        auto before = callbacks.load();
        if (!control(stream->resume()) || !await([&] { return callbacks.load() > before + 2; })) return 272;
        if (!control(stream->set_volume(0.25)) || gain.load() != 25) return 279;
        // Exclusive active leases must report busy, not synthesize another device.
        bool busy = false;
        auto second = Audio::create_platform_playback_stream(Audio::OutputState::Playing, 40,
            [](Span<float>, MonotonicTime) -> ReadonlySpan<float> { VERIFY_NOT_REACHED(); });
        second->when_rejected([&](Error&) { busy = true; });
        if (!await([&] { return busy; })) return 271;
        if (!control(stream->drain_buffer_and_suspend()) || running.load() || stopped_at.load() < last_data_end.load()) return 273;
        before = callbacks.load();
        if (!control(stream->resume()) || !await([&] { return callbacks.load() > before; })) return 274;
        if (!control(stream->discard_buffer_and_suspend()) || running.load()) return 275;
        // Destruction of an active stream joins its worker and closes the lease.
        if (!control(stream->resume())) return 276;
        stream = nullptr; created = nullptr;
        if (owned.load() || running.load()) return 277;
    }
    VERIFY(creation_placement == 19 && placements == 4 && restorations == placements);
    AluminOS::install_native_audio_backend(nullptr);
    if (closes.load() != 8 || begins.load() != stops.load() || !submissions.load()) return 278;
    fprintf(stderr, "current-audio: native-worker=verified timestamp=link-clock pcm=clamped drain=retired discard=stopped busy=rejected close=joined lifetimes=2\n");
    return 0;
}
