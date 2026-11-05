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
    };
    explicit KernelHttpBackend(Driver);
    bool supports_protocol(StringView protocol) const override { return protocol == "https"sv; }
    ErrorOr<NonnullOwnPtr<NativeHttpOperation>> start(NativeHttpRequest const&, NativeHttpCallbacks) override;
    static void headers(u64, u32, AluminosBrowserHeader const*, size_t);
    static void body(u64, AluminosBrowserBytes);
    static void finish(u64, u32);
private:
    Driver m_driver;
};
// Uses the real kernel ABI; the injectable Driver above is only a boundary for
// deterministic lifecycle tests, not an alternative browser network stack.
KernelHttpBackend create_kernel_http_backend();
}
