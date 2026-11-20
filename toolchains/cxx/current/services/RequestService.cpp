// SPDX-License-Identifier: MIT
#include "RequestService.h"
#include <AK/Checked.h>
#include <AK/Atomic.h>
#include <AK/HashMap.h>
#include <AK/Time.h>
#include <LibRequests/RequestTimingInfo.h>
#include <LibCore/EventLoop.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Port.h>
#include <LibHTTP/Cookie/ParsedCookie.h>
#include <LibHTTP/HSTS/ParsedHSTSPolicy.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibRequests/WebSocket.h>
#include <LibRequests/RequestTransferLease.h>
#include <LibURL/Site.h>
#include <RequestServer/RequestClientEndpoint.h>
#include <RequestServer/RequestServerEndpoint.h>
#include <RequestServer/RequestServerControlEndpoint.h>
#include <RequestServer/RequestServerControlClientEndpoint.h>

namespace AluminOS {
namespace {
constexpr size_t chunk_size = 64 * KiB;
constexpr unsigned window_size = 4;
constexpr size_t request_limit = 64;
AK::Atomic<unsigned> next_client_id { 1 };
class DataConnection;
using LeaseKey = Requests::RequestTransferLeaseKey;
struct LeaseOwner { WeakPtr<DataConnection> connection; u64 request; };
struct Leases final : RefCounted<Leases> {
    HashMap<LeaseKey, LeaseOwner> entries;
};
struct Route final : RefCounted<Route> {
    Route(WeakPtr<DataConnection> owner, u64 id) : connection(move(owner)), request(id) { }
    WeakPtr<DataConnection> connection;
    u64 request;
};

class DataConnection final : public IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint> {
public:
    DataConnection(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend, int id,
        NonnullRefPtr<Leases> leases, RequestServer::IsPrivate privacy = RequestServer::IsPrivate::No)
        : IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint>(*this, move(transport))
        , m_backend(backend), m_id(id), m_leases(move(leases)), m_privacy(privacy) { }
    void stop()
    {
        cancel_requests(); // Operations cancel before the IPC endpoint disappears.
        shutdown();
    }
    Function<void()> on_disconnect;
    Function<void(u64, URL::URL const&, Optional<HTTP::Cookie::PartitionContext> const&)> retrieve_cookie;
    Function<void(u64, URL::URL const&, Optional<HTTP::Cookie::PartitionContext> const&, Vector<HTTP::Cookie::ParsedCookie>, Optional<HTTP::HSTS::ParsedHSTSPolicy>)> store_response;
    void require_site_binding() { m_bound = true; }
    void bind(Utf16String top, Optional<Utf16String> frame)
    {
        for (auto const& site : m_sites) if (site.top == top && site.frame == frame) return;
        m_sites.append({ move(top), move(frame) });
    }
    void retrieved_cookie(u64 id, u64 token, String cookie)
    {
        auto* request = find(id);
        if (!request || token != id || !request->waiting_cookie) return;
        if (!HTTP::is_header_value(cookie)) { protocol_error(); return; }
        request->waiting_cookie = false;
        if (!cookie.is_empty()) request->pending->headers.append({ "Cookie", cookie.to_byte_string() });
        begin(id, *request);
    }
    void stored_response(u64 id, u64 token)
    {
        auto* request = find(id);
        if (!request || token != id || !request->waiting_store) return;
        request->waiting_store = false;
        request->cookies.clear();
        request->hsts.clear();
        publish_headers(id, *request);
        flush(id, *request);
    }
private:
    struct Request {
        AK_ALLOC_WITH_KMALLOC;
        OwnPtr<NativeHttpOperation> operation;
        Core::AnonymousBuffer staging;
        size_t length { 0 };
        u64 total { 0 };
        MonotonicTime admitted_at { MonotonicTime::now() };
        Requests::RequestTimingInfo timing;
        unsigned outstanding { 0 };
        bool headers { false }, terminal { false }, sent_finish { false }, flush_scheduled { false };
        Optional<Requests::NetworkError> error;
        Optional<NativeHttpRequest> pending;
        URL::URL url;
        Optional<HTTP::Cookie::PartitionContext> partition;
        bool credentials { false }, waiting_cookie { false }, waiting_store { false };
        Vector<HTTP::Header> response_headers;
        u32 status { 0 };
        RefPtr<Route> route;
        Optional<LeaseKey> lease;
        Optional<HTTP::NetworkIsolationKey> isolation_key;
        struct Chunk { Core::AnonymousBuffer buffer; size_t length; };
        Vector<Chunk> replay;
        Vector<HTTP::Cookie::ParsedCookie> cookies;
        Optional<HTTP::HSTS::ParsedHSTSPolicy> hsts;
    };
    void cancel_requests()
    {
        for (auto const& entry : m_requests)
            if (entry.value->lease.has_value()) m_leases->entries.remove(*entry.value->lease);
        m_requests.clear();
    }
    bool erase(u64 id)
    {
        auto* request = find(id);
        if (!request) return false;
        if (request->lease.has_value()) m_leases->entries.remove(*request->lease);
        return m_requests.remove(id);
    }
    static bool lease_full(Request const& request) { return request.lease.has_value() && request.replay.size() == window_size; }
    Request* find(u64 id)
    {
        auto it = m_requests.find(id);
        return it == m_requests.end() ? nullptr : it->value.ptr();
    }
    void protocol_error()
    {
        dbgln("Native RequestServer: invalid client message");
        stop();
        disconnected();
    }
    void disconnected() { if (on_disconnect) on_disconnect(); }
    void die() override { cancel_requests(); disconnected(); }
    Messages::RequestServer::IsSupportedProtocolResponse is_supported_protocol(ByteString protocol) override
    { return { m_backend.supports_protocol(protocol) }; }
    Messages::RequestServer::GetClientIdResponse get_client_id() override { return { m_id }; }

    void flush(u64 id, Request& request)
    {
        if (request.waiting_store || request.waiting_cookie) return;
        if (request.length && request.outstanding < window_size && !lease_full(request)) {
            auto length = exchange(request.length, 0);
            // Relinquish this allocation permanently. A delayed receiver may
            // retain it even after credit or cancellation; it is never recycled.
            auto buffer = exchange(request.staging, {});
            // Retain references, not copies. Even a consumer returning credits
            // cannot grow a leased replay prefix beyond this four-chunk window.
            if (request.lease.has_value()) request.replay.append({ buffer, length });
            async_native_body_chunk(id, move(buffer), length);
            ++request.outstanding;
        }
        if (request.terminal && !request.length && !request.sent_finish) {
            request.sent_finish = true;
            async_request_finished(id, request.total, request.timing, request.error);
        }
        if (!request.terminal && request.operation)
            request.operation->pause(request.outstanding == window_size || lease_full(request));
        if (request.sent_finish && !request.outstanding && !request.lease.has_value()) erase(id);
    }
    void schedule_flush(u64 id, Request& request)
    {
        if (exchange(request.flush_scheduled, true)) return;
        Core::deferred_invoke([weak = make_weak_ptr<DataConnection>(), id] {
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
        request->timing.response_end_microseconds = (MonotonicTime::now() - request->admitted_at).to_microseconds();
        request->terminal = true;
        request->error = error;
        if (!request->headers && !error.has_value()) request->error = Requests::NetworkError::IncompleteContent;
        // Do not destroy an operation while executing its completion callback.
        // Cancellation is idempotent and stops its producer without deleting it.
        if (request->operation) request->operation->cancel();
        request->waiting_cookie = false;
        schedule_flush(id, *request);
    }
    void body(u64 id, ReadonlyBytes bytes)
    {
        auto* request = find(id);
        if (!request || request->terminal) return;
        if (!request->headers) { finish(id, Requests::NetworkError::IncompleteContent); return; }
        while (!bytes.is_empty()) {
            if (request->length == chunk_size) {
                if (request->waiting_store || request->outstanding == window_size || lease_full(*request)) {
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
            if (!request->waiting_store && request->length == chunk_size && request->outstanding < window_size) flush(id, *request);
        }
        schedule_flush(id, *request);
    }
    void start_request(u64 id, ByteString method, URL::URL url, Vector<HTTP::Header> headers, ByteBuffer body,
        HTTP::CacheMode cache_mode, Optional<HTTP::NetworkIsolationKey> isolation_key, HTTP::Cookie::IncludeCredentials credentials,
        bool lease, Optional<u32>, bool notify_miss, i32, u64 originating_page_id) override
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
        if (!m_backend.supports_protocol(url.scheme()) || (url.port().has_value() && HTTP::is_bad_port(*url.port()))) {
            async_request_finished(id, 0, {}, Requests::NetworkError::MalformedUrl); return;
        }
        if ((lease && m_leases->entries.size() >= request_limit) || m_requests.size() >= request_limit || cache_mode == HTTP::CacheMode::OnlyIfCached
            || !may_use(isolation_key, url)) {
            async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); return;
        }
        auto request = make<Request>();
        request->route = adopt_ref(*new Route(make_weak_ptr<DataConnection>(), id));
        request->isolation_key = isolation_key;
        if (lease) {
            request->lease = LeaseKey { m_id, id };
            m_leases->entries.set(*request->lease, { make_weak_ptr<DataConnection>(), id });
        }
        request->url = url;
        request->credentials = credentials == HTTP::Cookie::IncludeCredentials::Yes;
        if (isolation_key.has_value()) request->partition = HTTP::Cookie::PartitionContext { isolation_key->top_level_site, isolation_key->has_cross_site_ancestor };
        request->pending = NativeHttpRequest { move(method), move(url), move(headers), move(body), cache_mode, move(isolation_key), originating_page_id };
        auto* admitted = request.ptr();
        m_requests.set(id, move(request));
        if (notify_miss) async_request_requires_network(id);
        if (admitted->credentials) {
            if (!retrieve_cookie) { finish(id, Requests::NetworkError::RequestServerDied); return; }
            admitted->waiting_cookie = true;
            retrieve_cookie(id, admitted->url, admitted->partition);
        } else begin(id, *admitted);
    }
    bool may_use(Optional<HTTP::NetworkIsolationKey> const& key, URL::URL const& url) const
    {
        if (!m_bound) return true;
        if (!key.has_value()) return false;
        bool known_top = false;
        for (auto const& site : m_sites) {
            if (site.top != key->top_level_site) continue;
            known_top = true;
            if (!key->frame_site.has_value() || site.frame == key->frame_site) return true;
        }
        auto destination = URL::Site::serialize_for_partitioning(url.origin());
        if (!destination.has_value() || key->frame_site != destination) return false;
        return (key->is_subframe_document && known_top)
            || (!key->is_subframe_document && key->is_cross_site_main_frame_navigation && key->top_level_site == *destination);
    }
    void begin(u64 id, Request& request)
    {
        auto route = request.route;
        auto operation = m_backend.start(*request.pending, {
            [route](u32 status, Vector<HTTP::Header> response_headers) {
                if (auto self = route->connection.strong_ref()) self->received_headers(route->request, status, move(response_headers));
            },
            [route](ReadonlyBytes bytes) { if (auto self = route->connection.strong_ref()) self->body(route->request, bytes); },
            [route](Optional<Requests::NetworkError> error) { if (auto self = route->connection.strong_ref()) self->finish(route->request, error); }
        });
        request.pending.clear();
        if (operation.is_error()) { finish(id, Requests::NetworkError::Unknown); return; }
        request.operation = operation.release_value();
        request.operation->pause(false);
    }
    void publish_headers(u64 id, Request& request)
    {
        auto headers = request.lease.has_value() ? request.response_headers : move(request.response_headers);
        async_headers_became_available(id, move(headers), request.status, {}, {}, 0, {}, Requests::CacheState::NotCached, {});
    }
    void received_headers(u64 id, u32 status, Vector<HTTP::Header> headers)
    {
        auto* request = find(id);
        if (!request || request->terminal) return;
        if (exchange(request->headers, true)) { finish(id, Requests::NetworkError::IncompleteContent); return; }
        request->timing.response_start_microseconds = (MonotonicTime::now() - request->admitted_at).to_microseconds();
        request->status = status;
        Vector<HTTP::Cookie::ParsedCookie> cookies;
        Optional<HTTP::HSTS::ParsedHSTSPolicy> hsts;
        bool saw_hsts = false;
        for (auto const& header : headers) {
            if (request->credentials && header.name.equals_ignoring_ascii_case("Set-Cookie"sv)) {
                if (auto text = String::from_utf8(header.value.view()); !text.is_error()) {
                    if (auto cookie = HTTP::Cookie::parse_cookie(request->url, text.value()); cookie.has_value()) cookies.append(cookie.release_value());
                }
            }
            if (!saw_hsts && request->url.scheme() == "https"sv && request->url.host().has_value()
                && request->url.host()->is_domain() && header.name.equals_ignoring_ascii_case("Strict-Transport-Security"sv)) {
                saw_hsts = true;
                hsts = HTTP::HSTS::parse_header(header.value);
            }
        }
        request->response_headers = move(headers);
        if (store_response && (!cookies.is_empty() || hsts.has_value())) {
            request->waiting_store = true;
            request->operation->pause(true);
            request->cookies = move(cookies);
            request->hsts = move(hsts);
            store_response(id, request->url, request->partition, request->cookies, request->hsts);
        } else publish_headers(id, *request);
    }
    void native_body_consumed(u64 id) override
    {
        auto* request = find(id);
        if (!request) return; // Credit may already be in flight at cancellation.
        if (!request->outstanding) { protocol_error(); return; }
        --request->outstanding;
        flush(id, *request);
    }
    Messages::RequestServer::StopRequestResponse stop_request(u64 id) override { return { erase(id) }; }
    void adopt_request(int source_client, u64 source_request, u64 id, bool preserve) override
    {
        if (m_last_id.has_value() && id <= *m_last_id) { protocol_error(); return; }
        m_last_id = id;
        LeaseKey key { source_client, source_request };
        auto lease = m_leases->entries.get(key);
        auto source = lease.has_value() ? lease->connection.strong_ref() : RefPtr<DataConnection> {};
        auto* request = source ? source->find(lease->request) : nullptr;
        if (!request || request->lease != key || source->m_privacy != m_privacy
            || !may_use(request->isolation_key, request->url)
            || (source.ptr() != this && m_requests.size() >= request_limit)
            || (request->waiting_cookie && !retrieve_cookie) || (request->waiting_store && !store_response)) {
            async_request_finished(id, 0, {}, Requests::NetworkError::Unknown); return;
        }
        auto previous_id = lease->request;
        auto owned = source->m_requests.take(previous_id).release_value();
        request->route->connection = make_weak_ptr<DataConnection>();
        request->route->request = id;
        request->outstanding = 0;
        request->sent_finish = false;
        request->flush_scheduled = false;
        if (preserve) m_leases->entries.set(key, { make_weak_ptr<DataConnection>(), id });
        else { m_leases->entries.remove(key); request->lease.clear(); }
        m_requests.set(id, move(owned));
        source->async_request_transferred(previous_id);
        if (request->waiting_cookie) {
            retrieve_cookie(id, request->url, request->partition);
            return;
        }
        if (request->waiting_store) {
            store_response(id, request->url, request->partition, request->cookies, request->hsts);
            return;
        }
        if (request->headers) publish_headers(id, *request);
        for (auto const& chunk : request->replay) {
            async_native_body_chunk(id, chunk.buffer, chunk.length);
            ++request->outstanding;
        }
        if (!preserve) request->replay.clear();
        flush(id, *request);
    }
    void release_request_transfer_lease(int source_client, u64 source_request) override
    {
        LeaseKey key { source_client, source_request };
        auto lease = m_leases->entries.get(key);
        if (!lease.has_value() || lease->connection.ptr() != this) return;
        auto id = lease->request;
        auto* request = find(id);
        VERIFY(request && request->lease == key);
        m_leases->entries.remove(key);
        request->lease.clear();
        request->replay.clear();
        flush(id, *request);
    }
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
    NonnullRefPtr<Leases> m_leases;
    RequestServer::IsPrivate m_privacy;
    Optional<u64> m_last_id;
    struct Site { Utf16String top; Optional<Utf16String> frame; };
    Vector<Site> m_sites;
    bool m_bound { false };
    HashMap<u64, NonnullOwnPtr<Request>> m_requests;
};
class Control final : public IPC::ConnectionToServer<RequestServerControlEndpoint, RequestServerControlClientEndpoint> {
public:
    Control(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend)
        : IPC::ConnectionToServer<RequestServerControlEndpoint, RequestServerControlClientEndpoint>(*this, move(transport)), m_backend(backend) { }
    void stop()
    {
        for (auto& entry : m_clients) {
            entry.value->on_disconnect = nullptr;
            entry.value->stop();
        }
        m_clients.clear();
        shutdown();
    }
private:
    void die() override { stop(); m_exit(0); }
    void unsupported(StringView operation)
    {
        dbgln("Native RequestServer: unsupported control operation {}", operation);
        die();
    }
    struct Client { IPC::TransportHandle handle; int id; };
    ErrorOr<Client> connect(RequestServer::IsPrivate privacy, RequestServer::SiteBinding binding)
    {
        if ((privacy != RequestServer::IsPrivate::No && privacy != RequestServer::IsPrivate::Yes)
            || (binding != RequestServer::SiteBinding::Bound && binding != RequestServer::SiteBinding::Unrestricted))
            return Error::from_errno(EINVAL);
        if (m_clients.size() >= 64) return Error::from_errno(ENOSPC);
        auto candidate = next_client_id.load();
        do {
            if (candidate >= NumericLimits<int>::max()) return Error::from_errno(ENOSPC);
        } while (!next_client_id.compare_exchange_strong(candidate, candidate + 1));
        int id = candidate;
        auto pair = TRY(IPC::Transport::create_paired());
        auto connection = adopt_ref(*new DataConnection(move(pair.local), m_backend, id, m_leases, privacy));
        if (binding == RequestServer::SiteBinding::Bound) connection->require_site_binding();
        auto weak = make_weak_ptr<Control>();
        connection->on_disconnect = [weak, id] {
            Core::deferred_invoke([weak, id] {
                if (auto self = weak.strong_ref()) {
                    if (self->m_clients.remove(id)) self->async_client_disconnected(id);
                }
            });
        };
        connection->retrieve_cookie = [weak, id](u64 request, URL::URL const& url, Optional<HTTP::Cookie::PartitionContext> const& partition) {
            if (auto self = weak.strong_ref()) self->async_retrieve_http_cookie(id, request, RequestServer::RequestType::Fetch, request, url, partition);
        };
        connection->store_response = [weak, id](u64 request, URL::URL const& url, Optional<HTTP::Cookie::PartitionContext> const& partition,
            Vector<HTTP::Cookie::ParsedCookie> cookies, Optional<HTTP::HSTS::ParsedHSTSPolicy> hsts) {
            if (auto self = weak.strong_ref()) self->async_store_response_cookies_and_hsts_policy(id, request, request, url, partition, move(cookies), move(hsts));
        };
        m_clients.set(id, move(connection));
        return Client { move(pair.remote_handle), id };
    }
    Messages::RequestServerControl::ConnectNewClientResponse connect_new_client(RequestServer::IsPrivate privacy, RequestServer::SiteBinding binding) override
    {
        auto result = connect(privacy, binding);
        if (result.is_error()) return { {}, -1 };
        return { move(result.value().handle), result.value().id };
    }
    Messages::RequestServerControl::ConnectNewClientsResponse connect_new_clients(size_t count, RequestServer::IsPrivate privacy, RequestServer::SiteBinding binding) override
    {
        Vector<IPC::TransportHandle> handles;
        Vector<int> ids;
        if (count > 64 - m_clients.size()) return { move(handles), move(ids) };
        for (size_t i = 0; i < count; ++i) {
            auto result = connect(privacy, binding);
            if (result.is_error()) {
                for (auto id : ids) { m_clients.get(id).value()->stop(); m_clients.remove(id); }
                return { {}, {} };
            }
            handles.append(move(result.value().handle));
            ids.append(result.value().id);
        }
        return { move(handles), move(ids) };
    }
    void bind_client_to_site(int id, Utf16String top, Optional<Utf16String> frame) override
    { if (auto client = m_clients.get(id); client.has_value()) client.value()->bind(move(top), move(frame)); }
    void retrieved_http_cookie(int id, u64 request, RequestServer::RequestType type, u64 token, String cookie) override
    {
        if (type != RequestServer::RequestType::Fetch) return;
        if (auto client = m_clients.get(id); client.has_value()) client.value()->retrieved_cookie(request, token, move(cookie));
    }
    void stored_response_cookies_and_hsts_policy(int id, u64 request, u64 token) override
    { if (auto client = m_clients.get(id); client.has_value()) client.value()->stored_response(request, token); }
    void set_disk_cache_settings(HTTP::DiskCacheSettings) override { async_disk_cache_size_changed(0); }
    void set_use_system_dns() override { } // The native backend uses the OS resolver.
    void set_dns_server(ByteString, u16, bool, bool) override { unsupported("custom DNS"sv); }
    void set_proxy_configuration(HTTP::ProxyConfiguration proxy) override { if (!proxy.is_empty()) unsupported("proxy"sv); }
    void set_performance_monitor_enabled(bool enabled) override { if (enabled) unsupported("network monitor"sv); }
    void estimate_cache_size_accessed_since(u64 id, UnixDateTime) override { async_estimated_cache_size(id, {}); }
    void remove_cache_entries_accessed_since(u64 id, UnixDateTime) override { async_removed_cache_entries(id); }
    void retrieve_cache_access_profile(u64 id, AK::Duration) override { async_retrieved_cache_access_profile(id, {}); }
    void remove_cache_entries_accessed_before(UnixDateTime) override { }
    NativeHttpBackend& m_backend;
    HashMap<int, NonnullRefPtr<DataConnection>> m_clients;
    NonnullRefPtr<Leases> m_leases { adopt_ref(*new Leases) };
    Function<void(int)> m_exit { NativeComponent::exit_handler() };
};
class ControlService final : public ComponentService {
public:
    ControlService(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend)
        : m_connection(adopt_ref(*new Control(move(transport), backend))) { }
    void shutdown() override { m_connection->stop(); m_connection = nullptr; }
private:
    RefPtr<Control> m_connection;
};
class Service final : public ComponentService {
public:
    Service(NonnullOwnPtr<IPC::Transport> transport, NativeHttpBackend& backend, int id)
        : m_connection(adopt_ref(*new DataConnection(move(transport), backend, id, adopt_ref(*new Leases))))
    { m_connection->on_disconnect = [exit = NativeComponent::exit_handler()] { exit(0); }; }
    void shutdown() override { m_connection->stop(); m_connection = nullptr; }
private:
    RefPtr<DataConnection> m_connection;
};
}
NativeComponent::InitResult create_request_service(IPC::TransportHandle handle, NativeHttpBackend& backend, int id)
{
    return make<Service>(TRY(handle.create_transport()), backend, id);
}
NativeComponent::InitResult create_request_control_service(IPC::TransportHandle handle, NativeHttpBackend& backend)
{
    return make<ControlService>(TRY(handle.create_transport()), backend);
}
ErrorOr<void> validate_request_server_options(ReadonlySpan<ByteString> arguments)
{
    for (size_t i = 0; i < arguments.size(); ++i) {
        if (arguments[i] == "--disable-sandbox"sv) continue;
        if (arguments[i] == "--cache-path"sv) {
            if (++i == arguments.size()) return Error::from_errno(EINVAL);
            continue; // No disk cache is opened in the native service.
        }
        if (arguments[i] == "--http-disk-cache-mode"sv) {
            if (++i == arguments.size()) return Error::from_errno(EINVAL);
            if (arguments[i] == "disabled"sv) continue;
        }
        return Error::from_errno(ENOTSUP);
    }
    return {};
}
}
