// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Function.h>
#include <AK/ByteBuffer.h>
#include <AK/NonnullOwnPtr.h>
#include <LibHTTP/Cache/CacheMode.h>
#include <LibHTTP/Header.h>
#include <LibHTTP/Proxy.h>
#include <LibHTTP/NetworkIsolationKey.h>
#include <LibRequests/NetworkError.h>

namespace AluminOS {
struct NativeHttpRequest {
    ByteString method;
    URL::URL url;
    Vector<HTTP::Header> headers;
    ByteBuffer body;
    HTTP::CacheMode cache_mode;
    Optional<HTTP::NetworkIsolationKey> network_isolation_key;
    u64 originating_page_id { 0 };
    Optional<HTTP::Proxy> proxy {};
    bool requires_destination_policy { false };
};
struct NativeHttpCallbacks {
    Function<void(u32, Vector<HTTP::Header>)> headers;
    Function<void(ReadonlyBytes)> body;
    Function<void(Optional<Requests::NetworkError>)> finish;
    // The transport owns the resolved candidates until it receives the decision.
    Function<void(Vector<URL::URL>, Vector<String>)> destination;
};
class NativeHttpOperation {
public:
    AK_ALLOC_WITH_KMALLOC;
    virtual ~NativeHttpOperation() = default;
    virtual void pause(bool) = 0;
    virtual void allow_destination() { VERIFY_NOT_REACHED(); }
    // Idempotent, also performed by destruction. Suppresses all future callbacks.
    virtual void cancel() = 0;
};
class NativeHttpBackend {
public:
    virtual ~NativeHttpBackend() = default;
    virtual bool supports_protocol(StringView) const = 0;
    // Owner-local, no inline callbacks. Accepted operations start paused. Headers,
    // body and terminal completion are ordered; a paused source can finish its
    // already decoded batch, at most 64 KiB, but must not read another batch.
    // Rejection retains no callbacks. Inputs are borrowed only for this call.
    // TLS verification, HTTP framing and
    // content decoding belong to the backend. No redirects are followed here.
    virtual ErrorOr<NonnullOwnPtr<NativeHttpOperation>> start(NativeHttpRequest const&, NativeHttpCallbacks) = 0;
};
}
