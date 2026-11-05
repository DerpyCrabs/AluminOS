// SPDX-License-Identifier: MIT
#include "ImageDecoderService.h"
#include <ImageDecoder/ConnectionFromClient.h>
namespace AluminOS {
namespace {
class ImageDecoderService final : public ComponentService {
public:
    explicit ImageDecoderService(NonnullOwnPtr<IPC::Transport> transport)
        : m_connection(ImageDecoder::ConnectionFromClient::construct(move(transport)))
    {
        m_connection->on_native_disconnect = [exit = NativeComponent::exit_handler()] { exit(0); };
    }
    void shutdown() override
    {
        m_connection->on_native_disconnect = nullptr;
        m_connection->stop_native_jobs();
        m_connection->shutdown();
        m_connection = nullptr;
    }
private:
    RefPtr<ImageDecoder::ConnectionFromClient> m_connection;
};
}
NativeComponent::InitResult create_image_decoder_service(IPC::TransportHandle handle)
{
    return make<ImageDecoderService>(TRY(handle.create_transport()));
}
}
