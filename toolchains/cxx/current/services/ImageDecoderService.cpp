// SPDX-License-Identifier: MIT
#include "ImageDecoderService.h"
#include <ImageDecoder/ConnectionFromClient.h>
#include <ImageDecoder/ControlConnection.h>
namespace AluminOS {
namespace {
class ImageDecoderService final : public ComponentService {
public:
    explicit ImageDecoderService(NonnullOwnPtr<IPC::Transport> transport)
    {
        ImageDecoder::ConnectionFromClient::start_native_service([exit = NativeComponent::exit_handler()] { exit(0); });
        m_connection = ImageDecoder::ControlConnection::construct(move(transport));
    }
    void shutdown() override
    {
        ImageDecoder::ConnectionFromClient::stop_native_service();
        m_connection->shutdown();
        m_connection = nullptr;
    }
private:
    RefPtr<ImageDecoder::ControlConnection> m_connection;
};
}
NativeComponent::InitResult create_image_decoder_service(IPC::TransportHandle handle)
{
    return make<ImageDecoderService>(TRY(handle.create_transport()));
}
}
