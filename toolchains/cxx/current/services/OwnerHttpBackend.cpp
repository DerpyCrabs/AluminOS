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
    void update(u64 id)
    {
        auto it = entries.find(id);
        if (it == entries.end() || it->value.terminal || !it->value.operation) return;
        auto& entry = it->value;
        entry.operation->pause(entry.paused || entry.queued >= window_bytes - decoded_batch);
    }
    void finish(u64 id, Optional<Requests::NetworkError> error)
    {
        auto it = entries.find(id);
        if (it == entries.end() || exchange(it->value.terminal, true)) return;
        deliver(it->value.route, [error](auto& callbacks) { callbacks.finish(error); });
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
        deliver(entry.route, [self = NonnullRefPtr(*this), id, bytes = copy.release_value()](auto& callbacks) {
            auto size = bytes.size();
            callbacks.body(bytes);
            self->post([id, size](Source& source) {
                auto it = source.entries.find(id);
                if (it == source.entries.end()) return;
                VERIFY(it->value.queued >= size);
                it->value.queued -= size;
                source.update(id);
            });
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
    void shutdown() override { m_source->closed = true; m_source->entries.clear(); }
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
        source->post([id](Source& value) { value.entries.remove(id); });
    }
    AK::ThreadID owner { AK::ThreadID::current() };
    NonnullRefPtr<Source> source;
    OwnPtr<NativeComponent> service;
    HashMap<u64, NonnullRefPtr<Route>> routes;
    u64 next { 1 };
    bool closed { false };
};
namespace {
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
        if (!m_state->routes.contains(m_id)) return;
        m_state->source->post([id = m_id, paused](Source& source) {
            auto it = source.entries.find(id);
            if (it == source.entries.end()) return;
            it->value.paused = paused;
            source.update(id);
        });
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
    m_state->service = nullptr; // Joins cancellation on the borrowed backend owner.
}
bool OwnerHttpBackend::supports_protocol(StringView protocol) const
{
    VERIFY(m_state->owner.is_current_thread());
    return protocol == "https"sv;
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
