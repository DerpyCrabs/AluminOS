// SPDX-License-Identifier: MIT
#include "KernelHttpBackend.h"
#include <AK/HashMap.h>
#include <AK/RefCounted.h>
#include <AK/ThreadID.h>
#include <LibCore/EventLoop.h>
#include <LibURL/Parser.h>
#include <errno.h>

namespace AluminOS {
namespace {
enum class Phase { Active, Terminal, Cancelled };
struct State final : RefCounted<State> {
    AK_ALLOC_WITH_KMALLOC;
    State(u64 identity, KernelHttpBackend::Driver value, URL::URL const& origin, NativeHttpCallbacks hooks)
        : id(identity), driver(value), url(origin), callbacks(move(hooks)) { }
    u64 id;
    KernelHttpBackend::Driver driver;
    URL::URL url;
    NativeHttpCallbacks callbacks;
    Phase phase { Phase::Active };
    KernelHttpBackend::Observation observation;
    void finish_observation()
    {
        auto value = exchange(observation, {});
        if (value.finished) value.finished(value.view, id);
    }
};
Optional<AK::ThreadID> owner;
u64 next_id { 0 };
HashMap<u64, NonnullRefPtr<State>> active;
void assert_owner()
{
    VERIFY(owner.has_value() && owner->is_current_thread());
}
RefPtr<State> lookup(u64 id)
{
    assert_owner();
    auto it = active.find(id);
    if (it == active.end()) return {};
    return it->value;
}
Optional<Requests::NetworkError> network_error(u32 code)
{
    switch (code) {
    case ALUMINOS_BROWSER_NETWORK_OK: return {};
    case ALUMINOS_BROWSER_NETWORK_DNS: return Requests::NetworkError::UnableToResolveHost;
    case ALUMINOS_BROWSER_NETWORK_CONNECT: return Requests::NetworkError::UnableToConnect;
    case ALUMINOS_BROWSER_NETWORK_TIMEOUT: return Requests::NetworkError::TimeoutReached;
    case ALUMINOS_BROWSER_NETWORK_INCOMPLETE: return Requests::NetworkError::IncompleteContent;
    case ALUMINOS_BROWSER_NETWORK_TLS: return Requests::NetworkError::SSLHandshakeFailed;
    case ALUMINOS_BROWSER_NETWORK_CERTIFICATE: return Requests::NetworkError::SSLVerificationFailed;
    default: return Requests::NetworkError::Unknown;
    }
}
class Operation final : public NativeHttpOperation {
public:
    explicit Operation(NonnullRefPtr<State> state) : m_state(move(state)) { }
    ~Operation() override { cancel(); }
    void cancel() override
    {
        assert_owner();
        auto previous = exchange(m_state->phase, Phase::Cancelled);
        if (previous != Phase::Active) return;
        // Remove the route before cancellation. Queued kernel callbacks can
        // arrive later, but cannot observe a freed sink or a reused identity.
        active.remove(m_state->id);
        m_state->driver.cancel(m_state->id);
        m_state->finish_observation();
    }
    void allow_destination() override
    {
        assert_owner();
        if (m_state->phase != Phase::Active) return;
        auto status = m_state->driver.allow_destination(m_state->id);
        if (status && status != ALUMINOS_BROWSER_NETWORK_CANCELLED)
            KernelHttpBackend::finish(m_state->id, status);
    }
    void pause(bool paused) override
    {
        assert_owner();
        if (m_state->phase != Phase::Active) return;
        auto status = m_state->driver.pause(m_state->id, paused);
        // A terminal kernel event may be queued after its native ID retired.
        // Do not replace that event or its error with a spurious pause failure.
        if (status == 0 || status == ALUMINOS_BROWSER_NETWORK_CANCELLED) return;
        active.remove(m_state->id);
        m_state->phase = Phase::Terminal;
        m_state->driver.cancel(m_state->id);
        m_state->finish_observation();
        Core::deferred_invoke([state = m_state, status] {
            if (state->phase == Phase::Terminal) state->callbacks.finish(network_error(status));
        });
    }
private:
    NonnullRefPtr<State> m_state;
};
AluminosBrowserBytes borrow(StringView bytes)
{
    return { reinterpret_cast<uint8_t const*>(bytes.characters_without_null_termination()), bytes.length() };
}
}
KernelHttpBackend::KernelHttpBackend(Driver driver) : m_driver(driver)
{
    VERIFY(driver.assert_owner && driver.start && driver.pause && driver.cancel);
    driver.assert_owner();
    if (!owner.has_value()) owner = AK::ThreadID::current();
    assert_owner();
}
ErrorOr<NonnullOwnPtr<NativeHttpOperation>> KernelHttpBackend::start(NativeHttpRequest const& request, NativeHttpCallbacks callbacks)
{
    assert_owner();
    m_driver.assert_owner();
    if (request.requires_destination_policy && (!m_driver.start_with_policy || !m_driver.allow_destination))
        return Error::from_errno(ENOTSUP);
    if (request.proxy.has_value() && (!m_driver.start_http_proxy || request.proxy->type != HTTP::Proxy::Type::HTTP || !request.proxy->userinfo.is_empty()))
        return Error::from_errno(ENOTSUP);
    if (!supports_protocol(request.url.scheme())) return Error::from_errno(ENOTSUP);
    if (next_id == NumericLimits<u64>::max()) return Error::from_errno(EOVERFLOW);
    auto id = ++next_id;
    auto url = request.url.serialize();
    Vector<AluminosBrowserHeader> headers;
    TRY(headers.try_ensure_capacity(request.headers.size()));
    for (auto const& header : request.headers) headers.unchecked_append({ borrow(header.name), borrow(header.value) });
    AluminosBrowserRequest native { id, borrow(request.method), borrow(url), { request.body.data(), request.body.size() },
        headers.data(), headers.size(), static_cast<uint32_t>(request.cache_mode) };
    // v2 disables shared TLS tickets before activation. The kernel also opens a
    // fresh TCP connection and has no response cache or cookie jar. Passing the
    // isolation key through a future ABI can enable partitioned ticket reuse;
    // dropping the key must never enable the legacy unpartitioned TLS cache.
    auto state = adopt_ref(*new State(id, m_driver, request.url, move(callbacks)));
    active.set(id, state);
    auto status = request.requires_destination_policy
        ? m_driver.start_with_policy(&native, request.proxy.has_value() ? borrow(request.proxy->host) : AluminosBrowserBytes {}, request.proxy.has_value() ? request.proxy->port : 0)
        : request.proxy.has_value()
        ? m_driver.start_http_proxy(&native, borrow(request.proxy->host), request.proxy->port)
        : m_driver.start(&native);
    if (status) {
        active.remove(id);
        state->phase = Phase::Cancelled;
        return Error::from_errno(status == ALUMINOS_BROWSER_NETWORK_UNSUPPORTED ? ENOTSUP : EIO);
    }
    if (m_observer) state->observation = m_observer(request.originating_page_id, id, request.url);
    return make<Operation>(move(state));
}
void KernelHttpBackend::destination(u64 id, AluminosBrowserBytes const* names, size_t count, uint8_t const* ips, size_t ip_count)
{
    auto state = lookup(id);
    if (!state) return;
    Vector<URL::URL> aliases;
    Vector<String> addresses;
    for (size_t i = 0; i < count; ++i) {
        auto host = URL::Parser::parse_host(StringView(reinterpret_cast<char const*>(names[i].data), names[i].size));
        if (!host.has_value()) {
            state->driver.cancel(id);
            finish(id, ALUMINOS_BROWSER_NETWORK_DNS);
            return;
        }
        auto url = state->url;
        url.set_host(*host);
        aliases.append(move(url));
    }
    for (size_t i = 0; i < ip_count; ++i) {
        auto ip = ips + 4 * i;
        addresses.append(MUST(String::formatted("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])));
    }
    state->callbacks.destination(move(aliases), move(addresses));
}
void KernelHttpBackend::headers(u64 id, u32 status, AluminosBrowserHeader const* headers, size_t count)
{
    auto state = lookup(id);
    if (!state) return;
    Vector<HTTP::Header> owned;
    owned.ensure_capacity(count);
    for (size_t i = 0; i < count; ++i) {
        auto const& header = headers[i];
        owned.unchecked_append({ ByteString(reinterpret_cast<char const*>(header.name.data), header.name.size),
            ByteString(reinterpret_cast<char const*>(header.value.data), header.value.size) });
    }
    state->callbacks.headers(status, move(owned));
}
void KernelHttpBackend::body(u64 id, AluminosBrowserBytes bytes)
{
    auto state = lookup(id);
    if (state) state->callbacks.body({ bytes.data, bytes.size });
}
void KernelHttpBackend::finish(u64 id, u32 code)
{
    auto state = lookup(id);
    if (!state) return;
    active.remove(id);
    state->phase = Phase::Terminal;
    state->finish_observation();
    // Keep State alive when the sink destroys its Operation inside this call.
    state->callbacks.finish(network_error(code));
}
}
