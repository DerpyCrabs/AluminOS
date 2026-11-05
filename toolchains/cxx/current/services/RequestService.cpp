// SPDX-License-Identifier: MIT
#include "RequestService.h"
#include <AK/Checked.h>
#include <AK/HashMap.h>
#include <LibCore/EventLoop.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Port.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibRequests/WebSocket.h>
#include <RequestServer/RequestClientEndpoint.h>
#include <RequestServer/RequestServerEndpoint.h>

namespace AluminOS {
namespace {
constexpr size_t chunk_size = 64 * KiB;
constexpr unsigned window_size = 4;
constexpr size_t request_limit = 64;

class Connection final : public IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint> {
public:
    Connection(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend, int id)
        : IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint>(*this, move(transport))
        , m_backend(backend), m_id(id) { }
    void stop()
    {
        m_requests.clear(); // Operations cancel before the IPC endpoint disappears.
        shutdown();
    }
private:
    struct Request {
        AK_ALLOC_WITH_KMALLOC;
        OwnPtr<NativeHttpOperation> operation;
        Core::AnonymousBuffer staging;
        size_t length { 0 };
        u64 total { 0 };
        unsigned outstanding { 0 };
        bool headers { false }, terminal { false }, sent_finish { false }, flush_scheduled { false };
        Optional<Requests::NetworkError> error;
    };
    Request* find(u64 id)
    {
        auto it = m_requests.find(id);
        return it == m_requests.end() ? nullptr : it->value.ptr();
    }
    void protocol_error()
    {
        dbgln("Native RequestServer: invalid client message");
        stop();
        NativeComponent::request_exit(0);
    }
    void die() override { m_requests.clear(); NativeComponent::request_exit(0); }
    Messages::RequestServer::IsSupportedProtocolResponse is_supported_protocol(ByteString protocol) override
    { return { protocol.is_one_of("http"sv, "https"sv) }; }
    Messages::RequestServer::GetClientIdResponse get_client_id() override { return { m_id }; }

    void flush(u64 id, Request& request)
    {
        if (request.length && request.outstanding < window_size) {
            auto length = exchange(request.length, 0);
            // Relinquish this allocation permanently. A delayed receiver may
            // retain it even after credit or cancellation; it is never recycled.
            async_native_body_chunk(id, exchange(request.staging, {}), length);
            ++request.outstanding;
        }
        if (request.terminal && !request.length && !request.sent_finish) {
            request.sent_finish = true;
            async_request_finished(id, request.total, {}, request.error);
        }
        if (!request.terminal)
            request.operation->pause(request.outstanding == window_size);
        if (request.sent_finish && !request.outstanding) m_requests.remove(id);
    }
    void schedule_flush(u64 id, Request& request)
    {
        if (exchange(request.flush_scheduled, true)) return;
        Core::deferred_invoke([weak = make_weak_ptr<Connection>(), id] {
            if (auto self = weak.strong_ref()) {
                if (auto* request = self->find(id)) {
                    request->flush_scheduled = false;
                    self->flush(id, *request);
                }
            }
        });
    }
    void finish(u64 id, Optional<Requests::NetworkError> error)
    {
        auto* request = find(id);
        if (!request || request->terminal) return;
        request->terminal = true;
        request->error = error;
        if (!request->headers && !error.has_value()) request->error = Requests::NetworkError::IncompleteContent;
        // Do not destroy an operation while executing its completion callback.
        // Cancellation is idempotent and stops its producer without deleting it.
        request->operation->cancel();
        schedule_flush(id, *request);
    }
    void body(u64 id, ReadonlyBytes bytes)
    {
        auto* request = find(id);
        if (!request || request->terminal) return;
        if (!request->headers) { finish(id, Requests::NetworkError::IncompleteContent); return; }
        while (!bytes.is_empty()) {
            if (request->length == chunk_size) {
                if (request->outstanding == window_size) {
                    // Backend violated its bounded decoded-batch contract. Never
                    // turn a stalled consumer into an unbounded body allocation.
                    finish(id, Requests::NetworkError::IncompleteContent); return;
                }
                flush(id, *request);
            }
            if (!request->staging.is_valid()) {
                auto buffer = Core::AnonymousBuffer::create_with_size(chunk_size);
                if (buffer.is_error()) { finish(id, Requests::NetworkError::Unknown); return; }
                request->staging = buffer.release_value();
            }
            auto count = min(bytes.size(), chunk_size - request->length);
            auto total = Checked<u64>(request->total);
            total += count;
            if (total.has_overflow()) { finish(id, Requests::NetworkError::IncompleteContent); return; }
            memcpy(request->staging.data<u8>() + request->length, bytes.data(), count);
            request->length += count;
            request->total = total.value();
            bytes = bytes.slice(count);
            if (request->length == chunk_size && request->outstanding < window_size) flush(id, *request);
        }
        schedule_flush(id, *request);
    }
    void start_request(u64 id, ByteString method, URL::URL url, Vector<HTTP::Header> headers, ByteBuffer body,
        HTTP::CacheMode cache_mode, Optional<HTTP::NetworkIsolationKey> isolation_key, HTTP::Cookie::IncludeCredentials credentials,
        bool lease, Optional<u32>, bool notify_miss, i32, u64) override
    {
        if ((m_last_id.has_value() && id <= *m_last_id) || !HTTP::is_method(method) || HTTP::is_forbidden_method(method)
            || static_cast<unsigned>(cache_mode) > static_cast<unsigned>(HTTP::CacheMode::OnlyIfCached)
            || (credentials != HTTP::Cookie::IncludeCredentials::Yes && credentials != HTTP::Cookie::IncludeCredentials::No)) {
            protocol_error(); return;
        }
        m_last_id = id; // A late backend callback can never reach a new request.
        for (auto const& header : headers) {
            if (!HTTP::is_header_name(header.name) || !HTTP::is_header_value(header.value)) {
                protocol_error(); return;
            }
        }
        if (!url.scheme().is_one_of("http"sv, "https"sv) || (url.port().has_value() && HTTP::is_bad_port(*url.port()))) {
            async_request_finished(id, 0, {}, Requests::NetworkError::MalformedUrl); return;
        }
        // This anonymous data-plane service does not maintain any shared cache,
        // cookies or network partition state. Do not pretend a credentialed fetch
        // or cache-only hit succeeded before its control policy is implemented.
        if (credentials != HTTP::Cookie::IncludeCredentials::No || lease || m_requests.size() >= request_limit
            || cache_mode == HTTP::CacheMode::OnlyIfCached) {
            async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); return;
        }
        auto weak = make_weak_ptr<Connection>();
        auto operation = m_backend.start({ move(method), move(url), move(headers), move(body), cache_mode, move(isolation_key) }, {
            [weak, id](u32 status, Vector<HTTP::Header> response_headers) {
                if (auto self = weak.strong_ref()) {
                    auto* request = self->find(id);
                    if (!request || request->terminal) return;
                    if (exchange(request->headers, true)) { self->finish(id, Requests::NetworkError::IncompleteContent); return; }
                    self->async_headers_became_available(id, move(response_headers), status, {}, {}, 0, {}, Requests::CacheState::NotCached, {});
                }
            },
            [weak, id](ReadonlyBytes bytes) { if (auto self = weak.strong_ref()) self->body(id, bytes); },
            [weak, id](Optional<Requests::NetworkError> error) { if (auto self = weak.strong_ref()) self->finish(id, error); }
        });
        if (operation.is_error()) { async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); return; }
        auto request = make<Request>();
        request->operation = operation.release_value();
        auto* admitted = request.ptr();
        m_requests.set(id, move(request));
        if (notify_miss) async_request_requires_network(id);
        admitted->operation->pause(false);
    }
    void native_body_consumed(u64 id) override
    {
        auto* request = find(id);
        if (!request) return; // Credit may already be in flight at cancellation.
        if (!request->outstanding) { protocol_error(); return; }
        --request->outstanding;
        flush(id, *request);
    }
    Messages::RequestServer::StopRequestResponse stop_request(u64 id) override { return { m_requests.remove(id) }; }
    void adopt_request(int, u64, u64 id, bool) override { async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); }
    void release_request_transfer_lease(int, u64) override { }
    Messages::RequestServer::ExportRequestResponse export_request(u64) override { return { {} }; }
    void import_request(u64 id, Requests::ExportedRequest, bool) override { async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); }
    void ensure_connection(u64, URL::URL, ::RequestServer::CacheLevel) override { } // Optional hint.
    void resolve_host(u64 id, ByteString) override { async_host_resolved(id, {}); }
    Messages::RequestServer::StoreCacheAssociatedDataResponse store_cache_associated_data(Optional<HTTP::NetworkIsolationKey>, URL::URL, ByteString, Vector<HTTP::Header>, Optional<u64>, HTTP::CacheEntryAssociatedData, Core::AnonymousBuffer) override { return { {}, 0 }; }
    Messages::RequestServer::RetrieveCacheAssociatedDataResponse retrieve_cache_associated_data(Optional<HTTP::NetworkIsolationKey>, URL::URL, ByteString, Vector<HTTP::Header>, Optional<u64>, HTTP::CacheEntryAssociatedData) override { return { {} }; }
    void websocket_connect(u64 id, URL::URL, Optional<HTTP::NetworkIsolationKey>, ByteString, Vector<ByteString>, Vector<ByteString>, Vector<HTTP::Header>) override
    { async_websocket_errored(id, static_cast<i32>(Requests::WebSocket::Error::CouldNotEstablishConnection)); async_websocket_closed(id, 1006, {}, false); }
    void websocket_send(u64, bool, ByteBuffer) override { }
    void websocket_send_shared(u64, bool, Core::AnonymousBuffer) override { }
    void websocket_close(u64 id, u16, ByteString) override { async_websocket_closed(id, 1006, {}, false); }

    NativeHttpBackend& m_backend;
    int m_id;
    Optional<u64> m_last_id;
    HashMap<u64, NonnullOwnPtr<Request>> m_requests;
};
class Service final : public ComponentService {
public:
    Service(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend, int id)
        : m_connection(adopt_ref(*new Connection(move(transport), backend, id))) { }
    void shutdown() override { m_connection->stop(); m_connection = nullptr; }
private:
    RefPtr<Connection> m_connection;
};
}
NativeComponent::InitResult create_request_service(IPC::TransportHandle handle, NativeHttpBackend& backend, int id)
{
    return make<Service>(TRY(handle.create_transport()), backend, id);
}
}
