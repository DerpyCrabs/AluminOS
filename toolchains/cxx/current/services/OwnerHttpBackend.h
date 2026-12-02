// SPDX-License-Identifier: MIT
#pragma once
#include "NativeHttpBackend.h"
#include <AK/NonnullRefPtr.h>
namespace Core { class WeakEventLoopReference; }
namespace AluminOS {
class OwnerHttpState;
// HTTPS adapter for an owner-bound backend. Both loops and the borrowed backend
// outlive this adapter and its operations. All public calls belong to the client
// owner. Shutdown joins source cleanup; steady-state commands never wait.
class OwnerHttpBackend final : public NativeHttpBackend {
public:
    AK_ALLOC_WITH_KMALLOC;
    static ErrorOr<NonnullOwnPtr<OwnerHttpBackend>> create(NonnullRefPtr<Core::WeakEventLoopReference>, NativeHttpBackend&);
    ~OwnerHttpBackend() override;
    ErrorOr<NonnullOwnPtr<NativeWebSocketOperation>> connect_websocket(NativeWebSocketRequest const&, NativeWebSocketCallbacks) override;
    bool supports_protocol(StringView) const override;
    ErrorOr<NonnullOwnPtr<NativeHttpOperation>> start(NativeHttpRequest const&, NativeHttpCallbacks) override;
private:
    explicit OwnerHttpBackend(NonnullRefPtr<OwnerHttpState>);
    NonnullRefPtr<OwnerHttpState> m_state;
};
}
