// Native platform implementation of the pinned LibMedia PlaybackStream contract.
// The engine's mixer, provider/decoder and callback algorithms stay unchanged.
#include "audio-v1.h"
#include "period.h"
#if defined(ALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS)
#    include "audio-diagnostic.h"
#endif
#include <AK/Atomic.h>
#include <AK/Queue.h>
#include <LibCore/ThreadedPromise.h>
#include <LibMedia/Audio/PlaybackStream.h>
#include <LibMedia/Audio/ChannelMap.h>
#include <LibThreading/ConditionVariable.h>
#include <LibThreading/Mutex.h>
#include <LibThreading/Thread.h>
#include <unistd.h>

namespace Audio {
#if defined(ALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS)
// Test-only lifetime pin. Its caller uses the real public PlaybackStream API;
// media data still comes from the original engine's decoder/mixing callback.
static Threading::Mutex diagnostic_mutex;
static RefPtr<PlaybackStream> diagnostic_stream;
// Deterministic test interleaving: the public discard owns acquisition of a
// genuinely submitted period. Only the diagnostic object defers the routine
// poll at this boundary; no samples or device completion status are fabricated.
static Atomic<bool> diagnostic_defer_completion {false};
static void diagnostic_register(NonnullRefPtr<PlaybackStream> const& stream)
{
    Threading::MutexLocker lock(diagnostic_mutex);
    VERIFY(!diagnostic_stream);
    diagnostic_stream=stream;
}
extern "C" uint32_t aluminos_audio_diagnostic_control(uint32_t action)
{
    RefPtr<PlaybackStream> stream;
    {
        Threading::MutexLocker lock(diagnostic_mutex);
        if (!diagnostic_stream) return 2;
        if (action==2) swap(stream,diagnostic_stream);
        else stream=diagnostic_stream;
    }
    if (action==2) {warnln("AUDIO-CONTROL released");return 0;}
    if (action!=1) return 3;
    diagnostic_defer_completion.store(true);
    warnln("AUDIO-CONTROL discard-request");
    stream->discard_buffer_and_suspend()
        ->when_resolved([]{diagnostic_defer_completion.store(false);warnln("AUDIO-CONTROL discard-resolved");})
        .when_rejected([](auto&&){diagnostic_defer_completion.store(false);warnln("AUDIO-CONTROL discard-rejected");});
    return 0;
}
#endif
class NativeAudioState final : public AtomicRefCounted<NativeAudioState> {
public:
    NativeAudioState(uint64_t token,u32 target_latency_ms, PlaybackStream::SampleSpecificationCallback&& selected, PlaybackStream::AudioDataRequestCallback&& data)
        : token(token), selected(move(selected)), data(move(data)), target_latency_ns(uint64_t(target_latency_ms)*1000000ull) { }
    ~NativeAudioState() { }
    void enqueue(Function<void()>&& task) {
        Threading::MutexLocker lock(mutex); tasks.enqueue(move(task)); wake.signal();
    }
    void exit() { Threading::MutexLocker lock(mutex); exiting.store(true); wake.signal(); }
    AK::Duration time() const { return AK::Duration::from_nanoseconds(played_ns.load()); }
    void update_time() {
        if (!playing && !ending) return;
        auto clock=aluminos_audio_v1_clock(token);
        auto now=clock.now_ns;
        auto elapsed=now>=segment_start ? now-segment_start : 0;
        auto native_frames=clock.completed_frames+clock.queued_frames;
        auto queued_accounting=native_frames>=segment_native_base ? native_frames-segment_native_base : 0;
        auto accounted=min(segment_frames,queued_accounting)*1000000000ull/48000;
        auto value=segment_base+min(elapsed,accounted);
        if (value>played_ns.load()) played_ns.store(value);
    }
    void resume(NonnullRefPtr<Core::ThreadedPromise<AK::Duration>> promise) {
        if (failed || ending) { promise->reject(Error::from_string_literal("Native audio stream is unavailable")); return; }
        if (!playing) {
            if (aluminos_audio_v1_begin(token)!=0) { failed=true; promise->reject(Error::from_string_literal("Native audio start failed")); return; }
            auto clock=aluminos_audio_v1_clock(token);segment_start=clock.now_ns;segment_native_base=clock.submitted_frames; segment_base=played_ns.load(); segment_frames=0;
            playing=true; underrun=false;priming=true;priming_deadline=clock.now_ns+target_latency_ns;
        }
        promise->resolve(time());
    }
    void suspend(NonnullRefPtr<Core::ThreadedPromise<void>> promise,bool discard) {
        if (failed) {promise->reject(Error::from_string_literal("Native audio failed"));return;}
        if (!playing && !ending) {promise->resolve();return;}
        update_time(); playing=false; ending=true; dropping |= discard; drains.enqueue(promise);
    }
    intptr_t run() {
        if (aluminos_audio_v1_bind(token)!=0) failed=true;
        // Matches the upstream platform interface: selection precedes any data
        // request, and every data request runs on this single control thread.
        selected(SampleSpecification(48000,ChannelMap::stereo()));
        for (;;) {
            for (;;) {
                if (ending) break;
                Optional<Function<void()>> task;
                {Threading::MutexLocker lock(mutex); if (!tasks.is_empty()) task=tasks.dequeue();}
                if (!task.has_value()) break;
                task.value()();
            }
            bool acquire_completion=true;
#if defined(ALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS)
            acquire_completion=!diagnostic_defer_completion.load();
#endif
            if ((pending || native_blocked) && acquire_completion) {
                auto status=aluminos_audio_v1_poll(token);
                if (status==0) {pending=false;native_blocked=false;}
                else if (status!=1) {failed=true;pending=false;native_blocked=false;}
            }
            update_time();
            if (exiting.load()) {playing=false;ending=true;dropping=true;}
            if (dropping) staged.discard();
            auto drain_time=segment_base+segment_frames*1000000000ull/48000;
            if (ending && !failed && !staged.ready() && (dropping || played_ns.load()>=drain_time)) {
                auto status=aluminos_audio_v1_end(token,dropping ? 1:0);
                if (status==0) {
                    pending=false;ending=false;dropping=false;
                    while (!drains.is_empty()) drains.dequeue()->resolve();
                } else if (status!=1) failed=true;
            }
            if (failed) {
                staged.discard();native_blocked=false;pending=false;
                while (!drains.is_empty()) drains.dequeue()->reject(Error::from_string_literal("Native audio device failure"));
                ending=false;playing=false;
            }
            if (exiting.load() && (!ending || failed)) {
                failed=true;
                for (;;) {
                    Optional<Function<void()>> task;
                    {Threading::MutexLocker lock(mutex);if(!tasks.is_empty())task=tasks.dequeue();}
                    if(!task.has_value())break;task.value()();
                }
                aluminos_audio_v1_close(token);return 0;
            }
            if (playing && !pending && !native_blocked && !ending && !failed && aluminos_audio_v1_clock(token).now_ns>=priming_deadline) {
                staged.prepare([&](int16_t* output,size_t) {
                    float input[960] {};
                    auto samples=data({input,960});
                    if (samples.size()>960 || (samples.size()%2)!=0 || (!samples.is_empty() && (samples.data()<input || samples.data()+samples.size()>input+960))) {
                        failed=true;return false;
                    }
                    if (samples.is_empty()) {
                        if (!underrun && underrun_callback) underrun_callback();
                        underrun=true;return false;
                    }
                    for (size_t i=0;i<samples.size();++i) {
                        auto value=samples[i]*volume;
                        if (!(value==value)) value=0;
                        value=clamp(value,-1.0,1.0);
                        output[i]=static_cast<int16_t>(value*32767.0);
                    }
                    return true;
                });
            }
            // Drain includes a callback result already pulled before the control
            // command. Discard deliberately drops it. Busy keeps the same PCM
            // and does not call the engine's data callback again.
            if (staged.ready() && !pending && !native_blocked && !failed && (playing || (ending && !dropping))) {
                auto before=aluminos_audio_v1_clock(token);
                auto status=staged.submit([&](int16_t const* pcm,size_t size){return aluminos_audio_v1_submit(token,pcm,size);});
                if (status==0) {
                    if (underrun || priming) {segment_start=before.now_ns;segment_native_base=before.submitted_frames;segment_base=played_ns.load();segment_frames=0;}
                    pending=true;segment_frames+=480;underrun=false;priming=false;
                } else if (status==1) native_blocked=true;
                else failed=true;
            }
            // Sleep/yield only the audio callback worker. The browser owner is
            // never polled or spin-waited for device completion by this backend.
            if (playing || pending || ending || native_blocked || staged.ready()) usleep(1000);
            else {Threading::MutexLocker lock(mutex);while(tasks.is_empty()&&!exiting.load())wake.wait();}
        }
    }
    uint64_t token;
    PlaybackStream::SampleSpecificationCallback selected;
    PlaybackStream::AudioDataRequestCallback data;
    Function<void()> underrun_callback;
    double volume {1.0};
private:
    Threading::Mutex mutex;
    Threading::ConditionVariable wake {mutex};
    Queue<Function<void()>> tasks;
    Queue<NonnullRefPtr<Core::ThreadedPromise<void>>> drains;
    Atomic<bool> exiting {false};
    Atomic<uint64_t> played_ns {0};
    StagedPeriod staged;
    uint64_t segment_start {0},segment_base {0},segment_frames {0},segment_native_base {0};
    uint64_t target_latency_ns {0},priming_deadline {0};
    bool playing {false},pending {false},native_blocked {false},ending {false},dropping {false},failed {false},underrun {false},priming {false};
};
class NativePlaybackStream final : public PlaybackStream {
public:
    explicit NativePlaybackStream(NonnullRefPtr<NativeAudioState> state): state(move(state)) { }
    ~NativePlaybackStream() override {state->exit();}
    void set_underrun_callback(Function<void()> callback) override {state->enqueue([state=state,callback=move(callback)]() mutable {state->underrun_callback=move(callback);});}
    NonnullRefPtr<Core::ThreadedPromise<AK::Duration>> resume() override {
        auto promise=Core::ThreadedPromise<AK::Duration>::create();state->enqueue([state=state,promise]{state->resume(promise);});return promise;
    }
    NonnullRefPtr<Core::ThreadedPromise<void>> drain_buffer_and_suspend() override {return suspend(false);}
    NonnullRefPtr<Core::ThreadedPromise<void>> discard_buffer_and_suspend() override {return suspend(true);}
    AK::Duration total_time_played() const override {return state->time();}
    NonnullRefPtr<Core::ThreadedPromise<void>> set_volume(double volume) override {
        auto promise=Core::ThreadedPromise<void>::create();state->enqueue([state=state,promise,volume] {state->volume=clamp(volume,0.0,1.0);promise->resolve();});return promise;
    }
private:
    NonnullRefPtr<Core::ThreadedPromise<void>> suspend(bool discard) {
        auto promise=Core::ThreadedPromise<void>::create();state->enqueue([state=state,promise,discard]{state->suspend(promise,discard);});return promise;
    }
    NonnullRefPtr<NativeAudioState> state;
};
ErrorOr<NonnullRefPtr<PlaybackStream>> PlaybackStream::create(OutputState initial,u32 target_latency_ms,SampleSpecificationCallback&& selected,AudioDataRequestCallback&& data)
{
    // Honor the requested priming latency before the first data request. This
    // lets the original provider prepare data without advancing the mixer with
    // early underflow; readiness never depends on inspecting sample values.
    // After priming, at most one10ms DMA period is outstanding.
    if (!selected || !data) return Error::from_string_literal("Missing native audio callback");
    auto token=aluminos_audio_v1_open();
    if (!token) return Error::from_string_literal("Native audio output is busy or unavailable");
    auto state_or_error=adopt_nonnull_ref_or_enomem(new(nothrow) NativeAudioState(token,target_latency_ms,move(selected),move(data)));
    if (state_or_error.is_error()){aluminos_audio_v1_close(token);return state_or_error.release_error();}
    auto state=state_or_error.release_value();
    auto thread=Threading::Thread::try_create("Native Audio"sv,[state] {return state->run();});
    if (thread.is_error()){aluminos_audio_v1_close(token);return thread.release_error();}
    auto stream_or_error=adopt_nonnull_ref_or_enomem(new(nothrow) NativePlaybackStream(state));
    if (stream_or_error.is_error()){aluminos_audio_v1_close(token);return stream_or_error.release_error();}
    thread.value()->start();thread.value()->detach();
    auto stream=stream_or_error.release_value();
#if defined(ALUMINOS_AUDIO_DIAGNOSTIC_CONTROLS)
    diagnostic_register(stream);
#endif
    if (initial==OutputState::Playing) {
        stream->resume()->when_resolved([](auto){ }).when_rejected([](auto&& error){warnln("Native audio initial resume: {}",error);});
    }
    return NonnullRefPtr<PlaybackStream>(move(stream));
}
}
