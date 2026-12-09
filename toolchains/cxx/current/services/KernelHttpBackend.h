// SPDX-License-Identifier: MIT
#pragma once
#include "NativeHttpBackend.h"
#include <aluminos/browser-stream-v2.h>

namespace AluminOS {
// A single network owner routes the kernel's borrowed response callbacks. IDs
// are global to this address space and never reused across clients or backends.
class KernelHttpBackend final : public NativeHttpBackend {
public:
    struct Driver {
        void (*assert_owner)();
        uint32_t (*start)(AluminosBrowserRequest const*);
        uint32_t (*pause)(uint64_t, uint32_t);
        void (*cancel)(uint64_t);
        uint32_t (*start_http_proxy)(AluminosBrowserRequest const*, AluminosBrowserBytes, uint16_t) { nullptr };
        uint32_t (*start_with_policy)(AluminosBrowserRequest const*, AluminosBrowserBytes, uint16_t) { nullptr };
        uint32_t (*allow_destination)(uint64_t) { nullptr };
    };
    explicit KernelHttpBackend(Driver);
    struct Observation {
        u64 view { 0 };
        void (*finished)(u64 view, u64 request) { nullptr };
    };
    // Runs on the network/OS owner. The returned completion is retained by the
    // operation, including after its view has closed; it must not pump or call JS.
    void set_observer(Function<Observation(u64 page, u64 request, URL::URL const&)> observer) { m_observer = move(observer); }
    bool supports_protocol(StringView protocol) const override { return protocol.is_one_of("https"sv, "http"sv); }
    ErrorOr<NonnullOwnPtr<NativeHttpOperation>> start(NativeHttpRequest const&, NativeHttpCallbacks) override;
    ErrorOr<NonnullOwnPtr<NativeWebSocketOperation>> connect_websocket(NativeWebSocketRequest const&, NativeWebSocketCallbacks) override;
    static void destination(u64, AluminosBrowserBytes const*, size_t, uint8_t const*, size_t);
    static void headers(u64, u32, AluminosBrowserHeader const*, size_t);
    static void body(u64, AluminosBrowserBytes);
    static void finish(u64, u32);
private:
    Driver m_driver;
    Function<Observation(u64, u64, URL::URL const&)> m_observer;
};
// Uses the real kernel ABI; the injectable Driver above is only a boundary for
// deterministic lifecycle tests, not an alternative browser network stack.
KernelHttpBackend create_kernel_http_backend();
}
