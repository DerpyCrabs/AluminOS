// SPDX-License-Identifier: MIT
#include "NativeActions.h"
#include <AK/HashMap.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/NumericLimits.h>
#include <AK/ThreadID.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibIPC/ConnectionFromClient.h>
#include <LibIPC/TransportHandle.h>
#include <NativeActionsClientEndpoint.h>
#include <NativeActionsServerEndpoint.h>

namespace AluminOS {
namespace {
constexpr size_t pending_limit = 32;
// Bound JSON without serializing/copying it again. Charge nodes as well as text;
// recursion has its own limit. The IPC transport separately bounds wire bytes.
bool charge(size_t& budget, size_t cost)
{
    if (cost > budget) return false;
    budget -= cost;
    return true;
}
bool bounded(JsonValue const& value, size_t& budget, unsigned depth = 0)
{
    if (depth > 16 || !charge(budget, 16)) return false;
    if (value.is_string()) return charge(budget, value.as_string().byte_count());
    if (value.is_array()) {
        if (value.as_array().size() > budget / 16) return false;
        for (auto const& item : value.as_array().values()) if (!bounded(item, budget, depth + 1)) return false;
    } else if (value.is_object()) {
        if (value.as_object().size() > budget / 16) return false;
        bool valid = true;
        value.as_object().for_each_member([&](auto const& key, auto const& item) {
            if (valid) valid = charge(budget, key.byte_count()) && bounded(item, budget, depth + 1);
        });
        return valid;
    }
    return true;
}
bool bounded(JsonValue const& value) { size_t budget = 64 * KiB; return bounded(value, budget); }
class Server final : public IPC::ConnectionToServer<NativeActionsServerEndpoint, NativeActionsClientEndpoint> {
public:
    Server(NonnullOwnPtr<IPC::Transport> transport, NativeActions::Executor executor)
        : IPC::ConnectionToServer<NativeActionsServerEndpoint, NativeActionsClientEndpoint>(*this, move(transport)), m_executor(move(executor)) { }
private:
    void invoke(u64 id, u64 capability, String name, JsonValue arguments) override
    {
        VERIFY(m_owner.is_current_thread());
        if (id <= m_last) { shutdown(); m_exit(EPROTO); return; }
        m_last = id;
        if (!capability || name.is_empty() || name.byte_count() > 128 || !bounded(arguments)) {
            async_completed(id, EINVAL, {}); return;
        }
        auto result = m_executor(capability, name, move(arguments));
        if (result.is_error()) {
            async_completed(id, result.error().is_errno() ? result.error().code() : EIO, {});
        } else if (!bounded(result.value())) {
            async_completed(id, EOVERFLOW, {});
        } else async_completed(id, 0, result.release_value());
    }
    void die() override { m_exit(0); }
    NativeActions::Executor m_executor;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    Function<void(int)> m_exit { NativeComponent::exit_handler() };
    u64 m_last { 0 };
};
class Service final : public ComponentService {
public:
    Service(NonnullOwnPtr<IPC::Transport> transport, NativeActions::Executor executor)
        : m_connection(adopt_ref(*new Server(move(transport), move(executor)))) { }
    void shutdown() override { m_connection->shutdown(); m_connection = nullptr; }
private:
    RefPtr<Server> m_connection;
};
}
class NativeActionsConnection final : public IPC::ConnectionFromClient<NativeActionsServerEndpoint, NativeActionsClientEndpoint> {
public:
    explicit NativeActionsConnection(NonnullOwnPtr<IPC::Transport> transport)
        : IPC::ConnectionFromClient<NativeActionsServerEndpoint, NativeActionsClientEndpoint>(*this, move(transport), 1) { }
    ErrorOr<void> invoke(u64 capability, String name, JsonValue arguments, NativeActions::Completion completion)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_closed || !is_open()) return Error::from_errno(EPIPE);
        if (!completion || !capability || name.is_empty() || name.byte_count() > 128 || !bounded(arguments)) return Error::from_errno(EINVAL);
        if (m_pending.size() == pending_limit) return Error::from_errno(EBUSY);
        if (m_next == NumericLimits<u64>::max()) return Error::from_errno(EOVERFLOW);
        auto id = m_next++;
        m_pending.set(id, move(completion));
        async_invoke(id, capability, move(name), move(arguments));
        return {};
    }
    void close()
    {
        VERIFY(m_owner.is_current_thread());
        m_closed = true;
        shutdown();
        m_pending.clear();
    }
private:
    void completed(u64 id, i32 status, JsonValue result) override
    {
        VERIFY(m_owner.is_current_thread());
        if (m_closed) return;
        NonnullRefPtr protector { *this };
        if (status < 0 || !bounded(result)) { shutdown(); die(); return; }
        auto completion = m_pending.take(id);
        if (!completion.has_value()) { shutdown(); die(); return; }
        completion.value()(status, move(result));
    }
    void die() override
    {
        if (exchange(m_closed, true)) return;
        NonnullRefPtr protector { *this };
        auto pending = move(m_pending);
        for (auto& entry : pending) entry.value(EPIPE, {});
    }
    AK::ThreadID m_owner { AK::ThreadID::current() };
    HashMap<u64, NativeActions::Completion> m_pending;
    u64 m_next { 1 };
    bool m_closed { false };
};
NativeActions::NativeActions(NonnullRefPtr<NativeActionsConnection> connection, NonnullOwnPtr<NativeComponent> service)
    : m_connection(move(connection)), m_service(move(service)) { }
ErrorOr<NonnullOwnPtr<NativeActions>> NativeActions::create(NonnullRefPtr<Core::WeakEventLoopReference> owner, Executor executor)
{
    if (!executor) return Error::from_errno(EINVAL);
    auto pair = TRY(IPC::Transport::create_paired());
    auto service = TRY(NativeComponent::start_on_loop(move(owner), [handle = move(pair.remote_handle), executor = move(executor)]() mutable -> NativeComponent::InitResult {
        return make<Service>(TRY(handle.create_transport()), move(executor));
    }));
    auto connection = adopt_ref(*new NativeActionsConnection(move(pair.local)));
    return adopt_own(*new NativeActions(move(connection), move(service)));
}
NativeActions::~NativeActions() { shutdown(); }
ErrorOr<void> NativeActions::invoke(u64 capability, String name, JsonValue arguments, Completion completion)
{
    if (!m_connection) return Error::from_errno(EPIPE);
    return m_connection->invoke(capability, move(name), move(arguments), move(completion));
}
void NativeActions::shutdown()
{
    if (m_connection) { m_connection->close(); m_connection = nullptr; }
    m_service = nullptr;
}
}
