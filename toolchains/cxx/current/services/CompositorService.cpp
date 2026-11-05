// SPDX-License-Identifier: MIT
#include "CompositorService.h"
#include <Compositor/ConnectionFromClient.h>

namespace AluminOS {
namespace {
class CompositorService final : public ComponentService {
public:
    CompositorService(NonnullOwnPtr<IPC::Transport> transport, RefPtr<Gfx::SkiaBackendContext> backend)
        : m_connection(Compositor::ConnectionFromClient::construct(move(transport), move(backend)))
    {
        m_connection->on_native_disconnect = [] { NativeComponent::request_exit(0); };
    }
    void shutdown() override
    {
        m_connection->stop_native_connections();
        m_connection = nullptr;
    }
    ~CompositorService() override { VERIFY(!m_connection); }
private:
    RefPtr<Compositor::ConnectionFromClient> m_connection;
};
}
NativeComponent::InitResult create_compositor_service(IPC::TransportHandle handle, RefPtr<Gfx::SkiaBackendContext> backend)
{
    return make<CompositorService>(TRY(handle.create_transport()), move(backend));
}
}
