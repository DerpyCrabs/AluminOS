// SPDX-License-Identifier: MIT
#include "../services/MediaService.h"
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibMediaClient/Client.h>
#include <stdio.h>

uint32_t current_media_service_probe()
{
    for (unsigned lifetime = 0; lifetime < 2; ++lifetime) {
        auto paired = MUST(IPC::Transport::create_paired());
        auto service = MUST(AluminOS::NativeComponent::start([handle = move(paired.remote_handle)]() mutable {
            return AluminOS::create_media_service(move(handle));
        }, 8 * MiB));
        auto control = adopt_ref(*new MediaClient::Client(move(paired.local)));
        auto connected = control->send_sync<Messages::MediaServer::ConnectNewClient>();
        if (!connected->handle().has_value() || connected->client_id() <= 0) return 252;
        auto client = adopt_ref(*new MediaClient::Client(MUST(connected->take_handle()->create_transport())));
        if (!client->query_decoder_capabilities("avc1.42E01E"sv).has_value()) return 253;
        if (client->query_decoder_capabilities("not-a-codec"sv).has_value()) return 254;
        // Start demuxer initialization without supplying any bytes. Shutdown
        // must cancel its blocking reads before waiting for source jobs.
        client->async_create_media_stream(1);
        client->async_create_playback_session(2, {});
        client->async_add_media_stream_source(2, 1);
        if (!client->query_decoder_capabilities("avc1.42E01E"sv).has_value()) return 256;
        // Queue replies and close before pumping them. Component shutdown must
        // join its jobs and retire both controller and renderer connections.
        for (unsigned i = 0; i < 8; ++i)
            (void)client->request_decoder_capabilities("avc1.42E01E"sv);
        client->shutdown();
        if (MUST(service->join(AK::Duration::from_seconds(3))) != 0) return 255;
        control->shutdown();
        Core::ThreadEventQueue::current().process();
    }
    fprintf(stderr, "current-media: upstream-service=verified renderer=connected h264=available invalid-codec=rejected pending-shutdown=joined blocked-source=cancelled lifetimes=2\n");
    return 0;
}
