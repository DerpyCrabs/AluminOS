// SPDX-License-Identifier: MIT
#include "OwnerHttpBackend.h"
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <AK/HashMap.h>
#include <AK/RefCounted.h>
#include <AK/ThreadID.h>
#include <LibCore/EventLoop.h>

namespace AluminOS {
namespace {
constexpr size_t window_bytes = 256 * KiB;
constexpr size_t decoded_batch = 64 * KiB;
struct Hooks final : RefCounted<Hooks> {
    explicit Hooks(NativeHttpCallbacks value) : callbacks(move(value)) { }
    NativeHttpCallbacks callbacks;
};
struct Route final : AtomicRefCounted<Route> {
    Route(u64 value, NativeHttpCallbacks hooks) : id(value), callbacks(adopt_ref(*new Hooks(move(hooks)))) { }
    u64 id;
    Atomic<bool> cancelled { false };
    RefPtr<Hooks> callbacks; // Client owner only; cleared before retirement.
    bool client_paused { false };
    bool drain_scheduled { false };
    Vector<ByteBuffer> buffered_bodies;
    size_t buffered_head { 0 };
    bool has_buffered_finish { false };
    Optional<Requests::NetworkError> buffered_finish;
};
constexpr size_t socket_window = 32 * MiB;
struct SocketHooks final : RefCounted<SocketHooks> {
    explicit SocketHooks(NativeWebSocketCallbacks hooks) : callbacks(move(hooks)) { }
    NativeWebSocketCallbacks callbacks;
};
struct SocketRoute final : AtomicRefCounted<SocketRoute> {
    explicit SocketRoute(NativeWebSocketCallbacks hooks) : callbacks(adopt_ref(*new SocketHooks(move(hooks)))) { }
    Atomic<bool> cancelled { false };
    RefPtr<SocketHooks> callbacks; // Accessed only on the client owner.
    size_t pending_sends { 0 }, pending_bytes { 0 };
};
struct Source final : AtomicRefCounted<Source> {
    struct Entry {
        NonnullRefPtr<Route> route;
        OwnPtr<NativeHttpOperation> operation;
        size_t queued { 0 };
        bool paused { true }, terminal { false };
    };
    Source(NonnullRefPtr<Core::WeakEventLoopReference> target, NonnullRefPtr<Core::WeakEventLoopReference> client, NativeHttpBackend& backend)
        : target(move(target)), client(move(client)), backend(backend) { }
    NonnullRefPtr<Core::WeakEventLoopReference> target, client;
    NativeHttpBackend& backend;
    HashMap<u64, Entry> entries; // Target owner only.
    struct SocketEntry {
        NonnullRefPtr<SocketRoute> route;
        OwnPtr<NativeWebSocketOperation> operation;
        size_t pending_messages { 0 }, pending_bytes { 0 };
    };
    HashMap<u64, SocketEntry> sockets;
    bool closed { false };
    void post(Function<void(Source&)> task)
    {
        if (auto loop = target->take()) loop->deferred_invoke([self = NonnullRefPtr(*this), task = move(task)] { if (!self->closed) task(*self); });
    }
    void deliver(NonnullRefPtr<Route> route, Function<void(NativeHttpCallbacks&)> task)
    {
        if (auto loop = client->take()) loop->deferred_invoke([route = move(route), task = move(task)] {
            if (!route->cancelled.load()) {
                auto hooks = route->callbacks; // A callback may cancel/destroy its operation.
                task(hooks->callbacks);
            }
        });
    }
    void socket_delivery(NonnullRefPtr<SocketRoute> route, Function<void(NativeWebSocketCallbacks&)> task)
    {
        if (auto loop = client->take()) loop->deferred_invoke([route = move(route), task = move(task)] {
            if (route->cancelled.load()) return;
            auto hooks = route->callbacks;
            task(hooks->callbacks);
        });
    }
    void close_socket(u64 id, u16 code, ByteString reason, bool clean)
    {
        auto entry = sockets.take(id);
        if (!entry.has_value()) return;
        socket_delivery(entry->route, [code, reason = move(reason), clean](auto& hooks) { hooks.closed(code, reason, clean); });
    }
    void fail_socket(u64 id)
    {
        auto it = sockets.find(id);
        if (it == sockets.end()) return;
        socket_delivery(it->value.route, [](auto& hooks) { hooks.error(0); });
        close_socket(id, 1006, {}, false);
    }
    void socket_message(u64 id, bool text, ByteBuffer bytes)
    {
        auto it = sockets.find(id);
        if (it == sockets.end()) return;
        auto& entry = it->value;
        auto size = bytes.size();
        if (entry.pending_messages >= 64 || size > socket_window - entry.pending_bytes) { fail_socket(id); return; }
        ++entry.pending_messages;
        entry.pending_bytes += size;
        socket_delivery(entry.route, [self = NonnullRefPtr(*this), id, text, bytes = move(bytes), size](auto& hooks) mutable {
            hooks.message(text, move(bytes));
            self->post([id, size](Source& source) {
                auto it = source.sockets.find(id);
                if (it == source.sockets.end()) return;
                --it->value.pending_messages;
                it->value.pending_bytes -= size;
            });
        });
    }
    void connect_socket(u64 id, NonnullRefPtr<SocketRoute> route, NativeWebSocketRequest request)
    {
        if (route->cancelled.load()) return;
        sockets.set(id, { route, {} });
        auto self = NonnullRefPtr(*this);
        auto operation = backend.connect_websocket(request, {
            [self, route](Vector<URL::URL> aliases, Vector<String> addresses) {
                self->socket_delivery(route, [aliases = move(aliases), addresses = move(addresses)](auto& hooks) mutable {
                    hooks.destination(move(aliases), move(addresses));
                });
            },
            [self, route](ByteString protocol) {
                self->socket_delivery(route, [protocol = move(protocol)](auto& hooks) { hooks.connected(protocol); });
            },
            [self, id](bool text, ByteBuffer data) { self->socket_message(id, text, move(data)); },
            [self, route](i32 error) { self->socket_delivery(route, [error](auto& hooks) { hooks.error(error); }); },
            [self, id](u16 code, ByteString reason, bool clean) { self->close_socket(id, code, move(reason), clean); }
        });
        if (operation.is_error()) { fail_socket(id); return; }
        sockets.find(id)->value.operation = operation.release_value();
    }
    void command_socket(u64 id, Function<bool(NativeWebSocketOperation&)> command)
    {
        auto it = sockets.find(id);
        if (it != sockets.end() && !it->value.route->cancelled.load() && !command(*it->value.operation)) fail_socket(id);
    }
    void update(u64 id)
    {
        auto it = entries.find(id);
        if (it == entries.end() || it->value.terminal || !it->value.operation) return;
        auto& entry = it->value;
        entry.operation->pause(entry.paused || entry.queued >= window_bytes - decoded_batch);
    }
    void release_queued(u64 id, size_t size)
    {
        post([id, size](Source& source) {
            auto it = source.entries.find(id);
            if (it == source.entries.end()) return;
            VERIFY(it->value.queued >= size);
            it->value.queued -= size;
            source.update(id);
        });
    }
    void schedule_drain(NonnullRefPtr<Route> route)
    {
        if (exchange(route->drain_scheduled, true)) return;
        Core::deferred_invoke([self = NonnullRefPtr(*this), route = move(route)] {
            route->drain_scheduled = false;
            while (!route->cancelled.load() && route->callbacks && !route->client_paused
                && route->buffered_head < route->buffered_bodies.size()) {
                auto bytes = move(route->buffered_bodies[route->buffered_head++]);
                if (route->buffered_head == route->buffered_bodies.size()) {
                    route->buffered_bodies.clear();
                    route->buffered_head = 0;
                }
                auto size = bytes.size();
                auto callbacks = route->callbacks;
                callbacks->callbacks.body(bytes);
                self->release_queued(route->id, size);
            }
            if (!route->cancelled.load() && route->callbacks && !route->client_paused
                && route->buffered_head == route->buffered_bodies.size()
                && exchange(route->has_buffered_finish, false)) {
                auto callbacks = route->callbacks;
                callbacks->callbacks.finish(route->buffered_finish);
            }
        });
    }
    void finish(u64 id, Optional<Requests::NetworkError> error)
    {
        auto it = entries.find(id);
        if (it == entries.end() || exchange(it->value.terminal, true)) return;
        auto route = it->value.route;
        if (auto loop = client->take()) loop->deferred_invoke([route = move(route), error] {
            if (route->cancelled.load() || !route->callbacks) return;
            if (route->client_paused || route->buffered_head < route->buffered_bodies.size()) {
                route->has_buffered_finish = true;
                route->buffered_finish = error;
                return;
            }
            auto callbacks = route->callbacks;
            callbacks->callbacks.finish(error);
        });
    }
    void body(u64 id, ReadonlyBytes bytes)
    {
        if (bytes.is_empty()) return;
        auto it = entries.find(id);
        if (it == entries.end() || it->value.terminal) return;
        auto& entry = it->value;
        if (bytes.size() > decoded_batch || bytes.size() > window_bytes - entry.queued) {
            finish(id, Requests::NetworkError::Unknown);
            entry.operation->cancel();
            return;
        }
        auto copy = ByteBuffer::copy(bytes);
        if (copy.is_error()) { finish(id, Requests::NetworkError::Unknown); entry.operation->cancel(); return; }
        entry.queued += bytes.size();
        update(id);
        auto route = entry.route;
        if (auto loop = client->take()) loop->deferred_invoke([self = NonnullRefPtr(*this), route = move(route), bytes = copy.release_value()]() mutable {
            if (route->cancelled.load() || !route->callbacks) return;
            if (route->client_paused || route->buffered_head < route->buffered_bodies.size()) {
                // Keep Source::Entry::queued held until actual delivery so client
                // buffering remains strictly bounded by window_bytes (256 KiB).
                route->buffered_bodies.append(move(bytes));
                return;
            }
            auto size = bytes.size();
            auto callbacks = route->callbacks;
            callbacks->callbacks.body(bytes);
            self->release_queued(route->id, size);
        });
    }
    void start(NonnullRefPtr<Route> route, NativeHttpRequest request)
    {
        if (route->cancelled.load()) return;
        auto id = route->id;
        entries.set(id, { route, {}, 0, true, false });
        auto self = NonnullRefPtr(*this);
        auto operation = backend.start(request, {
            [self, id](u32 status, Vector<HTTP::Header> headers) {
                auto it = self->entries.find(id);
                if (it == self->entries.end() || it->value.terminal) return;
                self->deliver(it->value.route, [status, headers = move(headers)](auto& callbacks) mutable { callbacks.headers(status, move(headers)); });
            },
            [self, id](ReadonlyBytes bytes) { self->body(id, bytes); },
            [self, id](auto error) { self->finish(id, error); },
            [self, id](Vector<URL::URL> aliases, Vector<String> addresses) {
                auto it = self->entries.find(id);
                if (it == self->entries.end() || it->value.terminal) return;
                self->deliver(it->value.route, [aliases = move(aliases), addresses = move(addresses)](auto& callbacks) mutable {
                    callbacks.destination(move(aliases), move(addresses));
                });
            }
        });
        if (operation.is_error()) { finish(id, Requests::NetworkError::Unknown); return; }
        entries.find(id)->value.operation = operation.release_value();
    }
};
class Service final : public ComponentService {
public:
    explicit Service(NonnullRefPtr<Source> source) : m_source(move(source)) { }
    void shutdown() override { m_source->closed = true; m_source->entries.clear(); m_source->sockets.clear(); }
private:
    NonnullRefPtr<Source> m_source;
};
}
class OwnerHttpState final : public AtomicRefCounted<OwnerHttpState> {
public:
    explicit OwnerHttpState(NonnullRefPtr<Source> source) : source(move(source)) { }
    void cancel(u64 id)
    {
        VERIFY(owner.is_current_thread());
        auto route = routes.take(id);
        if (!route.has_value()) return;
        route.value()->cancelled.store(true);
        route.value()->callbacks = nullptr;
        route.value()->buffered_bodies.clear();
        route.value()->buffered_head = 0;
        route.value()->has_buffered_finish = false;
        source->post([id](Source& value) { value.entries.remove(id); });
    }
    void cancel_socket(u64 id)
    {
        VERIFY(owner.is_current_thread());
        auto route = sockets.take(id);
        if (!route.has_value()) return;
        route.value()->cancelled.store(true);
        route.value()->callbacks = nullptr;
        source->post([id](Source& value) { value.sockets.remove(id); });
    }
    HashMap<u64, NonnullRefPtr<SocketRoute>> sockets;
    AK::ThreadID owner { AK::ThreadID::current() };
    NonnullRefPtr<Source> source;
    OwnPtr<NativeComponent> service;
    HashMap<u64, NonnullRefPtr<Route>> routes;
    u64 next { 1 };
    bool closed { false };
};
namespace {
class OwnerSocketOperation final : public NativeWebSocketOperation {
public:
    OwnerSocketOperation(NonnullRefPtr<OwnerHttpState> state, u64 id) : m_state(move(state)), m_id(id) { }
    ~OwnerSocketOperation() override { cancel(); }
    void cancel() override { m_state->cancel_socket(m_id); }
    bool decide(bool allowed) override { return post([allowed](auto& op) { return op.decide(allowed); }); }
    bool close(u16 code, ByteString const& reason) override { return post([code, reason](auto& op) { return op.close(code, reason); }); }
    bool send(bool text, ReadonlyBytes bytes) override
    {
        VERIFY(m_state->owner.is_current_thread());
        auto it = m_state->sockets.find(m_id);
        if (it == m_state->sockets.end()) return false;
        auto route = it->value;
        auto size = bytes.size();
        if (route->pending_sends >= 64 || size > socket_window - route->pending_bytes) return false;
        auto copy = ByteBuffer::copy(bytes);
        if (copy.is_error()) return false;
        ++route->pending_sends;
        route->pending_bytes += size;
        auto client = m_state->source->client;
        return post([route, client, size, text, bytes = copy.release_value()](auto& op) {
            auto result = op.send(text, bytes);
            if (auto loop = client->take()) loop->deferred_invoke([route, size] {
                --route->pending_sends;
                route->pending_bytes -= size;
            });
            return result;
        });
    }
private:
    bool post(Function<bool(NativeWebSocketOperation&)> command)
    {
        VERIFY(m_state->owner.is_current_thread());
        if (!m_state->sockets.contains(m_id)) return false;
        m_state->source->post([id = m_id, command = move(command)](Source& source) mutable { source.command_socket(id, move(command)); });
        return true;
    }
    NonnullRefPtr<OwnerHttpState> m_state;
    u64 m_id;
};
class Operation final : public NativeHttpOperation {
public:
    Operation(NonnullRefPtr<OwnerHttpState> state, u64 id) : m_state(move(state)), m_id(id) { }
    ~Operation() override { cancel(); }
    void cancel() override { m_state->cancel(m_id); }
    void allow_destination() override
    {
        VERIFY(m_state->owner.is_current_thread());
        if (!m_state->routes.contains(m_id)) return;
        m_state->source->post([id = m_id](Source& source) {
            auto it = source.entries.find(id);
            if (it != source.entries.end() && !it->value.terminal)
                it->value.operation->allow_destination();
        });
    }
    void pause(bool paused) override
    {
        VERIFY(m_state->owner.is_current_thread());
        auto it = m_state->routes.find(m_id);
        if (it == m_state->routes.end()) return;
        auto route = it->value;
        route->client_paused = paused;
        m_state->source->post([id = m_id, paused](Source& source) {
            auto entry = source.entries.find(id);
            if (entry == source.entries.end()) return;
            entry->value.paused = paused;
            source.update(id);
        });
        if (!paused && (route->buffered_head < route->buffered_bodies.size() || route->has_buffered_finish))
            m_state->source->schedule_drain(move(route));
    }
private:
    NonnullRefPtr<OwnerHttpState> m_state;
    u64 m_id;
};
}
OwnerHttpBackend::OwnerHttpBackend(NonnullRefPtr<OwnerHttpState> state) : m_state(move(state)) { }
ErrorOr<NonnullOwnPtr<OwnerHttpBackend>> OwnerHttpBackend::create(NonnullRefPtr<Core::WeakEventLoopReference> owner, NativeHttpBackend& backend)
{
    auto source = adopt_ref(*new Source(move(owner), Core::EventLoop::current_weak(), backend));
    auto state = adopt_ref(*new OwnerHttpState(source));
    state->service = TRY(NativeComponent::start_on_loop(source->target, [source]() -> NativeComponent::InitResult { return make<Service>(source); }));
    return adopt_own(*new OwnerHttpBackend(move(state)));
}
OwnerHttpBackend::~OwnerHttpBackend()
{
    VERIFY(m_state->owner.is_current_thread());
    m_state->closed = true;
    while (!m_state->routes.is_empty()) m_state->cancel(m_state->routes.begin()->key);
    while (!m_state->sockets.is_empty()) m_state->cancel_socket(m_state->sockets.begin()->key);
    m_state->service = nullptr; // Joins cancellation on the borrowed backend owner.
}
ErrorOr<NonnullOwnPtr<NativeWebSocketOperation>> OwnerHttpBackend::connect_websocket(NativeWebSocketRequest const& request, NativeWebSocketCallbacks callbacks)
{
    VERIFY(m_state->owner.is_current_thread());
    if (m_state->closed) return Error::from_errno(EPIPE);
    if (m_state->sockets.size() >= 64) return Error::from_errno(EBUSY);
    if (m_state->next == NumericLimits<u64>::max()) return Error::from_errno(EOVERFLOW);
    auto id = m_state->next++;
    auto route = adopt_ref(*new SocketRoute(move(callbacks)));
    m_state->sockets.set(id, route);
    m_state->source->post([id, route, request](Source& source) mutable { source.connect_socket(id, route, move(request)); });
    return make<OwnerSocketOperation>(m_state, id);
}
bool OwnerHttpBackend::supports_protocol(StringView protocol) const
{
    VERIFY(m_state->owner.is_current_thread());
    return protocol.is_one_of("https"sv, "http"sv);
}
ErrorOr<NonnullOwnPtr<NativeHttpOperation>> OwnerHttpBackend::start(NativeHttpRequest const& request, NativeHttpCallbacks callbacks)
{
    VERIFY(m_state->owner.is_current_thread());
    if (m_state->closed) return Error::from_errno(EPIPE);
    if (!supports_protocol(request.url.scheme())) return Error::from_errno(ENOTSUP);
    if (m_state->routes.size() >= 64) return Error::from_errno(EBUSY);
    if (m_state->next == NumericLimits<u64>::max()) return Error::from_errno(EOVERFLOW);
    NativeHttpRequest owned { request.method, request.url, request.headers, TRY(ByteBuffer::copy(request.body)), request.cache_mode, request.network_isolation_key, request.originating_page_id, request.proxy, request.requires_destination_policy };
    auto id = m_state->next++;
    auto route = adopt_ref(*new Route(id, move(callbacks)));
    m_state->routes.set(id, route);
    m_state->source->post([route, request = move(owned)](Source& source) mutable { source.start(route, move(request)); });
    return make<Operation>(m_state, id);
}
}
