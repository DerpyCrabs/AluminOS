// SPDX-License-Identifier: MIT
#include "MediaService.h"
#include "../gpu/NativeVideoDecoder.h"
#include <LibMedia/DecoderRegistrations.h>
#include <LibMediaCodecs/FFmpeg/BundledFFmpeg.h>
#include <LibAudio/ClientConnection.h>
#include <LibMedia/PlaybackManager.h>
#include <MediaServer/ConnectionFromClient.h>
#include <pthread.h>

namespace AluminOS {
namespace {
// Registries are immutable while decoder workers run. Native components share
// an address space, so repeat service startup must not rewrite these vectors.
pthread_once_t codecs_once = PTHREAD_ONCE_INIT;
void install_codecs()
{
    MUST(Media::FFmpeg::load_bundled_ffmpeg());
    Media::install_video_decoders({ native_video_decoders(), Media::ffmpeg_video_decoders() });
    Media::install_audio_decoders({ Media::audio_decoders() });
}
class MediaService final : public ComponentService {
public:
    explicit MediaService(NonnullOwnPtr<IPC::Transport> transport)
    {
        MediaServer::ConnectionFromClient::start_native_service([exit = NativeComponent::exit_handler()] { exit(0); });
        Media::PlaybackManager::set_native_source_executor([](Function<void()> job) {
            MediaServer::ConnectionFromClient::submit_native_job(move(job));
        });
        m_connection = MediaServer::ConnectionFromClient::construct(move(transport), MediaServer::ConnectionFromClient::Role::Controller);
        Audio::ClientConnection::set_transport_factory([connection = m_connection] {
            return connection->request_audio_server_transport();
        });
    }
    void shutdown() override
    {
        Media::PlaybackManager::set_native_source_executor({});
        MediaServer::ConnectionFromClient::stop_native_service();
        Audio::ClientConnection::reset_native_connection();
        m_connection = nullptr;
    }
private:
    RefPtr<MediaServer::ConnectionFromClient> m_connection;
};
}
NativeComponent::InitResult create_media_service(IPC::TransportHandle handle)
{
    auto transport = TRY(handle.create_transport());
    VERIFY(pthread_once(&codecs_once, install_codecs) == 0);
    return make<MediaService>(move(transport));
}
}
