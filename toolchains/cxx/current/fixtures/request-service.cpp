// SPDX-License-Identifier: MIT
#include "../services/RequestService.h"
#include <AK/Atomic.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibRequests/RequestClient.h>
#include <LibRequests/Request.h>
#include <LibURL/Parser.h>
#include <stdio.h>

namespace {
constexpr size_t response_size = 640 * KiB + 17;
struct Observed {
    unsigned mode;
    AK::Atomic<size_t> produced { 0 };
    AK::Atomic<unsigned> starts { 0 }, live { 0 }, pauses { 0 }, resumes { 0 };
    AK::Atomic<bool> paused { true };
};
// Deterministic source, not an HTTP implementation. The service and RequestClient
// under test are the production data plane on different native loop owners.
class Operation final : public AluminOS::NativeHttpOperation {
public:
    Operation(AluminOS::NativeHttpCallbacks callbacks, Observed& observed)
        : m_callbacks(move(callbacks)), m_observed(observed)
    {
        m_observed.live.fetch_add(1);
        m_timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1), [this] { tick(); });
    }
    ~Operation() override { cancel(); m_observed.live.fetch_sub(1); }
    void pause(bool paused) override
    {
        if (m_cancelled || m_paused == paused) return;
        m_paused = paused;
        m_observed.paused.store(paused);
        if (paused) { m_observed.pauses.fetch_add(1); m_timer->stop(); }
        else { m_observed.resumes.fetch_add(1); m_timer->start(); }
    }
    void cancel() override { m_cancelled = true; m_timer->stop(); }
private:
    void tick()
    {
        if (m_cancelled || m_paused) return;
        if (!exchange(m_headers, true)) m_callbacks.headers(200, { { "Content-Type", "application/octet-stream" } });
        if (m_observed.mode == 4) {
            // Broken source: keeps delivering more than a bounded decoded batch
            // after pause. The service must fail without growing its queue.
            u8 bytes[16 * KiB] {};
            for (unsigned i = 0; i < 40 && !m_cancelled; ++i) m_callbacks.body(bytes);
            return;
        }
        auto count = min(response_size - m_sent, size_t(16 * KiB));
        u8 bytes[16 * KiB];
        for (size_t i = 0; i < count; ++i) bytes[i] = (m_sent + i) % 251;
        m_sent += count;
        m_observed.produced.store(m_sent);
        m_callbacks.body({ bytes, count });
        if (m_sent == response_size) {
            m_timer->stop();
            m_callbacks.finish({});
        }
    }
    AluminOS::NativeHttpCallbacks m_callbacks;
    Observed& m_observed;
    RefPtr<Core::Timer> m_timer;
    size_t m_sent { 0 };
    bool m_headers { false }, m_paused { true }, m_cancelled { false };
};
class Backend final : public AluminOS::NativeHttpBackend {
public:
    explicit Backend(Observed& observed) : m_observed(observed) { }
    bool supports_protocol(StringView protocol) const override { return protocol == "https"sv; }
    ErrorOr<NonnullOwnPtr<AluminOS::NativeHttpOperation>> start(AluminOS::NativeHttpRequest const& request, AluminOS::NativeHttpCallbacks callbacks) override
    {
        VERIFY(request.method == "GET" && request.url.scheme() == "https" && request.body.is_empty());
        m_observed.starts.fetch_add(1);
        return make<Operation>(move(callbacks), m_observed);
    }
private:
    Observed& m_observed;
};
class Service final : public AluminOS::ComponentService {
public:
    explicit Service(Observed& observed) : backend(observed) { }
    void shutdown() override { service->shutdown(); service = nullptr; }
    Backend backend;
    OwnPtr<AluminOS::ComponentService> service;
};
void run(unsigned mode)
{
    Observed observed { mode };
    auto pair = MUST(IPC::Transport::create_paired());
    auto server = MUST(AluminOS::NativeComponent::start([handle = move(pair.remote_handle), &observed]() mutable -> AluminOS::NativeComponent::InitResult {
        auto owner = make<Service>(observed);
        owner->service = TRY(AluminOS::create_request_service(move(handle), owner->backend, 82));
        return owner;
    }, 2 * MiB));
    RefPtr<Requests::RequestClient> client = MUST(try_make_ref_counted<Requests::RequestClient>(move(pair.local), 82));
    if (mode == 0) VERIFY(client->is_supported_protocol("https") && !client->is_supported_protocol("http"));
    auto request = client->start_request(mode == 6 ? "CONNECT" : "GET", URL::Parser::basic_parse("https://example.invalid/stream"sv).value(), {}, {},
        mode == 3 ? HTTP::CacheMode::OnlyIfCached : HTTP::CacheMode::NoStore,
        mode == 2 ? HTTP::Cookie::IncludeCredentials::Yes : HTTP::Cookie::IncludeCredentials::No);
    VERIFY(request);
    size_t received = 0;
    bool finished = false, cancelled = false, expired = false, headers = false;
    request->set_unbuffered_request_callbacks([&](auto...) { headers = true; }, [&](Requests::ResponseData data) {
        VERIFY(headers);
        for (auto byte : data.bytes()) { VERIFY(byte == (mode == 4 ? 0 : received % 251)); ++received; }
        if (mode == 1) { VERIFY(request->stop()); cancelled = true; }
    }, [](auto) { VERIFY_NOT_REACHED(); }, [&](u64 total, auto const&, auto error) {
        if (mode >= 2) VERIFY(error.has_value());
        else VERIFY(!error.has_value() && total == response_size && received == total);
        finished = true;
    });
    request->set_body_delivery_paused(true);
    unsigned phase = 0, held_ticks = 0;
    size_t paused_bytes = 0;
    auto timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(5), [&] {
        if (mode == 4) { request->resume_body_delivery(); return; }
        if (phase == 0 && observed.pauses.load()) {
            VERIFY(received == 0 && !finished);
            paused_bytes = observed.produced.load();
            VERIFY(paused_bytes <= 256 * KiB && paused_bytes > 1234);
            phase = 1;
            if (mode == 5) cancelled = true; // Disconnect with live source work below.
        } else if (phase == 1) {
            VERIFY(observed.produced.load() == paused_bytes && received == 0);
            if (++held_ticks == 3) { phase = 2; request->resume_body_delivery_up_to(1234); }
        } else if (phase == 2 && received == 1234) {
            VERIFY(observed.produced.load() == paused_bytes && !finished);
            if (++held_ticks == 6) { phase = 3; request->resume_body_delivery(); }
        }
    });
    auto watchdog = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
    timer->start(); watchdog->start();
    while (!finished && !cancelled && !expired) Core::EventLoop::current().pump();
    timer->stop(); watchdog->stop();
    VERIFY(!expired);
    if (mode == 0) VERIFY(finished && phase == 3 && observed.resumes.load() > 1);
    if (mode == 1) VERIFY(cancelled && !finished && received == 1234 && observed.produced.load() == paused_bytes);
    if (mode == 2 || mode == 3) VERIFY(finished && !headers && observed.starts.load() == 0 && received == 0);
    if (mode == 4) VERIFY(finished && received <= 320 * KiB);
    if (mode == 5) VERIFY(cancelled && !finished && received == 0 && observed.live.load() == 1);
    if (mode == 6) VERIFY(finished && !client->is_open() && observed.starts.load() == 0 && received == 0);
    request = nullptr;
    client->shutdown_for_owner(); client = nullptr;
    VERIFY(MUST(server->join(AK::Duration::from_seconds(2))) == 0);
    Core::ThreadEventQueue::current().process();
    VERIFY(observed.live.load() == 0);
}
}
uint32_t current_request_service_probe()
{
    for (unsigned mode = 0; mode < 7; ++mode) run(mode);
    fprintf(stderr, "current-request-service: production-ipc=verified source=scripted paused-source=verified partial-credit=verified cancellation=verified anonymous-only=explicit cache-only=reject bounded-overrun=reject forbidden-method=reject active-disconnect=cancelled shutdown=joined\n");
    return 0;
}
