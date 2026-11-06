// SPDX-License-Identifier: MIT
#include "../services/AudioService.h"
#include <LibAudio/ClientConnection.h>
#include <LibAudio/OutputSession.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibWebView/AudioServerControlClient.h>
#include <stdio.h>

uint32_t current_audio_service_probe()
{
    {
        // The public API must not mask a missing AudioServer with NullPlaybackStream.
        bool rejected = false, resolved = false, expired = false;
        auto promise = Audio::PlaybackStream::create(Audio::OutputState::Suspended, 40,
            Audio::OutputSession::create(Audio::PlaybackGroupId { 1 }),
            [](Span<float>, MonotonicTime) -> ReadonlySpan<float> { VERIFY_NOT_REACHED(); });
        promise->when_resolved([&](auto&) { resolved = true; });
        promise->when_rejected([&](Error&) { rejected = true; });
        auto timer = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        timer->start();
        while (!rejected && !resolved && !expired) Core::EventLoop::current().pump();
        timer->stop();
        if (!rejected || resolved || expired) return 264;
    }
    for (unsigned lifetime = 0; lifetime < 2; ++lifetime) {
        auto paired = MUST(IPC::Transport::create_paired());
        auto service = MUST(AluminOS::NativeComponent::start([handle = move(paired.remote_handle)]() mutable {
            return AluminOS::create_audio_service(move(handle));
        }, 8 * MiB));
        auto control = adopt_ref(*new WebView::AudioServerControlClient(move(paired.local)));
        auto connected = control->send_sync<Messages::AudioServerControl::ConnectNewClient>(42);
        if (!connected->handle().has_value()) return 260;
        auto client = adopt_ref(*new Audio::ClientConnection(MUST(connected->take_handle()->create_transport())));
        bool devices = false, rejected = false, resolved = false, expired = false;
        client->watch_devices([&](ErrorOr<Audio::AudioDeviceEnumeration> list) { devices = !list.is_error(); });
        auto group = Audio::PlaybackGroupId { 1 };
        control->send_sync<Messages::AudioServerControl::AuthorizePlaybackGroup>(42, group);
        auto session = Audio::OutputSession::create(group);
        auto stream = client->create_stream(Audio::OutputState::Suspended, 40, session,
            [](Span<float>, MonotonicTime) -> ReadonlySpan<float> { VERIFY_NOT_REACHED(); });
        stream->when_resolved([&](auto&) { resolved = true; });
        stream->when_rejected([&](Error&) { rejected = true; });
        auto timer = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        timer->start();
        while ((!devices || (!rejected && !resolved)) && !expired) Core::EventLoop::current().pump();
        timer->stop();
        // The Cxx fixture has no audio device. Success here would hide a null fallback.
        if (expired || !devices || !rejected || resolved) return 261;
        auto second = control->send_sync<Messages::AudioServerControl::ConnectNewClient>(43);
        if (!second->handle().has_value()) return 262;
        auto pending_transport = MUST(second->take_handle()->create_transport());
        control->shutdown();
        if (MUST(service->join(AK::Duration::from_seconds(3))) != 0) return 263;
        client->shutdown();
        Core::ThreadEventQueue::current().process();
    }
    fprintf(stderr, "current-audio: upstream-service=verified clients=2 missing-device=rejected null-fallback=absent shutdown=joined lifetimes=2\n");
    return 0;
}
