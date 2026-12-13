// SPDX-License-Identifier: MIT
#include "../services/BrowserServices.h"
#include "../services/RequestService.h"
#include "FontProvider.h"
#include <AK/Atomic.h>
#include <AK/ThreadID.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibRequests/RequestControlClient.h>
#include <LibRequests/RequestClient.h>
#include <LibRequests/Request.h>
#include <LibURL/Parser.h>
#include <LibURL/Site.h>
#include <stdio.h>

namespace {
AK::Atomic<char const*> progress { "initialization" };
void mark(char const* stage) { progress.store(stage); }
struct Observed { AK::Atomic<unsigned> starts { 0 }, cookies { 0 }, live { 0 }; };
Observed* current_observed;
class Operation final : public AluminOS::NativeHttpOperation {
public:
    Operation(AluminOS::NativeHttpCallbacks callbacks, Observed& observed, bool pending)
        : m_callbacks(move(callbacks)), m_observed(observed), m_pending(pending)
    {
        observed.live.fetch_add(1);
        m_timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(1), [this] {
            m_callbacks.headers(200, { { "Set-Cookie", "session=next; Secure; HttpOnly" },
                { "Strict-Transport-Security", "max-age=3600; includeSubDomains" },
                { "Strict-Transport-Security", "max-age=0" } });
            VERIFY(m_paused); // The service waits for the UI storage acknowledgement.
            u8 bytes[] { 3, 1, 4, 1, 5 };
            m_callbacks.body(bytes); // Already decoded batch, allowed after pause.
            m_callbacks.finish({});
        });
    }
    ~Operation() override { cancel(); m_observed.live.fetch_sub(1); }
    void pause(bool paused) override
    {
        m_paused = paused;
        if (m_cancelled || m_pending) return;
        if (paused) m_timer->stop();
        else if (!exchange(m_started, true)) m_timer->start();
    }
    void cancel() override { m_cancelled = true; m_timer->stop(); }
private:
    AluminOS::NativeHttpCallbacks m_callbacks;
    Observed& m_observed;
    RefPtr<Core::Timer> m_timer;
    bool m_pending, m_paused { true }, m_started { false }, m_cancelled { false };
};
class Backend final : public AluminOS::NativeHttpBackend {
public:
    explicit Backend(Observed& observed) : m_observed(observed) { }
    bool supports_protocol(StringView protocol) const override { return protocol == "https"sv; }
    ErrorOr<NonnullOwnPtr<AluminOS::NativeHttpOperation>> start(AluminOS::NativeHttpRequest const& request, AluminOS::NativeHttpCallbacks callbacks) override
    {
        VERIFY(m_owner.is_current_thread() && request.network_isolation_key.has_value());
        m_observed.starts.fetch_add(1);
        for (auto const& header : request.headers) if (header.name == "Cookie") {
            VERIFY(header.value == "session=from-ui"); m_observed.cookies.fetch_add(1);
        }
        return make<Operation>(move(callbacks), m_observed, request.method == "HEAD");
    }
private:
    Observed& m_observed;
    AK::ThreadID m_owner { AK::ThreadID::current() };
};
void wait_for(Function<bool()> condition)
{
    bool expired = false;
    auto timer = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
    timer->start();
    while (!condition() && !expired) Core::EventLoop::current().pump();
    timer->stop();
    if (expired) fprintf(stderr, "current-request-control: timeout at %s starts=%u live=%u\n", progress.load(), current_observed->starts.load(), current_observed->live.load());
    VERIFY(!expired);
}
void check_frontend(Observed& observed)
{
    Core::ProcessSpawnOptions options;
    Vector<ByteString> arguments { "--cache-path", "/unused", "--http-disk-cache-mode", "disabled" };
    options.arguments = arguments.span();
    mark("spawn");
    auto spawned = MUST(WebView::Process::spawn_with_transport(WebView::ProcessType::RequestServer, options, false));
    auto* component = spawned.process.native_component();
    VERIFY(component && spawned.process.pid() == -1);
    auto control = MUST(try_make_ref_counted<Requests::RequestControlClient>(move(spawned.transport)));
    namespace C = Messages::RequestServerControl;
    mark("connect");
    auto connected = control->send_sync<C::ConnectNewClient>(RequestServer::IsPrivate::No, RequestServer::SiteBinding::Bound);
    auto id = connected->client_id(); VERIFY(id > 0);
    RefPtr<Requests::RequestClient> client = MUST(try_make_ref_counted<Requests::RequestClient>(MUST(connected->take_handle().create_transport()), id));
    auto url = URL::Parser::basic_parse("https://example.invalid/body"sv).value();
    auto site = URL::Site::serialize_for_partitioning(url.origin()).value();
    HTTP::NetworkIsolationKey key { site, site };
    unsigned phase = 0, retrieved = 0, stored = 0, bodies = 0;
    bool headers = false, finished = false, cancelled = false, failed = false;
    RefPtr<Requests::Request> request;
    control->on_retrieve_http_cookie = [&](int client_id, auto const& cookie_url, auto const& partition, HTTP::Cookie::SameSiteContext same_site) {
        VERIFY(same_site.status == HTTP::Cookie::SameSiteStatus::SameSite);
        VERIFY(client_id == id && cookie_url == url && partition.has_value() && partition->top_level_site == site);
        ++retrieved;
        if (phase == 3) { VERIFY(request->stop()); cancelled = true; return String {}; }
        VERIFY(phase == 1 && observed.starts.load() == 0);
        return "session=from-ui"_string;
    };
    control->on_store_response_cookies_and_hsts_policy = [&](int client_id, auto const& cookie_url, auto const& partition, HTTP::Cookie::SameSiteContext same_site, auto const& cookies, auto const& hsts) {
        VERIFY(same_site.status == HTTP::Cookie::SameSiteStatus::SameSite);
        VERIFY(client_id == id && cookie_url == url && partition.has_value() && partition->top_level_site == site);
        VERIFY(hsts.has_value() && hsts->max_age == AK::Duration::from_seconds(3600) && hsts->include_sub_domains);
        if (phase == 1) VERIFY(cookies.size() == 1 && cookies[0].name == "session"sv && cookies[0].value == "next"sv && cookies[0].http_only_attribute_present);
        else VERIFY(phase == 2 && cookies.is_empty());
        // Let both owners process pending messages before the upstream control
        // client sends its acknowledgement on return from this callback.
        bool elapsed = false;
        auto timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(10), [&] { elapsed = true; });
        timer->start(); wait_for([&] { return elapsed; });
        VERIFY(!headers && bodies == 0 && !finished);
        ++stored;
    };
    auto fetch = [&](ByteString method, HTTP::Cookie::IncludeCredentials credentials) {
        headers = finished = failed = false; bodies = 0;
        request = client->start_request(method, url, HTTP::Cookie::SameSiteContext::same_site(), {}, {}, HTTP::CacheMode::NoStore, credentials,
            Requests::RequestClient::TransferLease::No, {}, Requests::RequestClient::CacheMissNotification::No, 0, key);
        request->set_unbuffered_request_callbacks([&](auto...) { VERIFY(stored == phase); headers = true; },
            [&](Requests::ResponseData data) { VERIFY(headers && data.bytes().size() == 5 && data.bytes()[0] == 3 && data.bytes()[4] == 5); ++bodies; },
            [](auto) { VERIFY_NOT_REACHED(); }, [&](u64 total, auto const&, auto error) {
                failed = error.has_value(); finished = true;
                if (!failed) VERIFY(headers && bodies == 1 && total == 5);
            });
    };
    mark("unbound rejection");
    fetch("GET", HTTP::Cookie::IncludeCredentials::No);
    wait_for([&] { return finished; }); VERIFY(failed && !headers && observed.starts.load() == 0);
    (void)control->send_sync<C::BindClientToSite>(id, site, Optional<Utf16String> { site }, true, true);
    mark("credentialed fetch");
    phase = 1; fetch("GET", HTTP::Cookie::IncludeCredentials::Yes);
    wait_for([&] { return finished; }); VERIFY(!failed && retrieved == 1 && stored == 1 && observed.cookies.load() == 1);
    mark("anonymous fetch");
    phase = 2; fetch("GET", HTTP::Cookie::IncludeCredentials::No);
    wait_for([&] { return finished; }); VERIFY(!failed && retrieved == 1 && stored == 2 && observed.cookies.load() == 1);
    mark("cookie cancellation");
    phase = 3; fetch("GET", HTTP::Cookie::IncludeCredentials::Yes);
    wait_for([&] { return cancelled; });
    // Drain the now-late cookie response with a synchronous control round trip.
    (void)control->send_sync<C::BindClientToSite>(id, site, Optional<Utf16String> { site }, true, true);
    VERIFY(!finished && observed.starts.load() == 2);

    bool disconnected = false;
    control->on_client_disconnected = [&](int closed) { VERIFY(closed == id); disconnected = true; };
    mark("client disconnection");
    request = nullptr; client->shutdown_for_owner(); client = nullptr;
    wait_for([&] { return disconnected; });
    auto another = control->send_sync<C::ConnectNewClient>(RequestServer::IsPrivate::Yes, RequestServer::SiteBinding::Unrestricted);
    VERIFY(another->client_id() > id);
    client = MUST(try_make_ref_counted<Requests::RequestClient>(MUST(another->take_handle().create_transport()), another->client_id()));
    mark("pending fetch");
    phase = 4; fetch("HEAD", HTTP::Cookie::IncludeCredentials::No);
    // A deliberately silent source sends no IPC to wake this loop when admitted.
    auto poll = Core::Timer::create_repeating(AK::Duration::from_milliseconds(5), [] { });
    poll->start();
    wait_for([&] { return observed.live.load() == 1 && observed.starts.load() == 3; });
    poll->stop();
    mark("control shutdown");
    control->shutdown();
    wait_for([&] { return finished; }); VERIFY(failed && !headers);
    request = nullptr; client->shutdown_for_owner(); client = nullptr;
    VERIFY(MUST(component->join(AK::Duration::from_seconds(2))) == 0 && observed.live.load() == 0);
    Core::ThreadEventQueue::current().process();
}
}
uint32_t current_request_control_probe()
{
    Vector<ByteString> unsupported { "--http-disk-cache-mode", "enabled" };
    VERIFY(AluminOS::validate_request_server_options(unsupported).is_error());
    Observed observed;
    current_observed = &observed;
    Backend backend(observed);
    WebView::Process::set_native_factory(AluminOS::browser_service_factory(fixture_font_provider(), Core::EventLoop::current_weak(),
        []() -> ErrorOr<RefPtr<Gfx::SkiaBackendContext>> { return nullptr; }, {}, &backend));
    ScopeGuard reset = [] { WebView::Process::set_native_factory({}); };
    auto frontend = MUST(AluminOS::NativeComponent::start([&]() -> AluminOS::NativeComponent::InitResult {
        check_frontend(observed);
        class Frontend final : public AluminOS::ComponentService { public: void shutdown() override { } };
        Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
        return make<Frontend>();
    }, 2 * MiB));
    wait_for([&] { return frontend->finished(); });
    VERIFY(MUST(frontend->join(AK::Duration::from_seconds(2))) == 0);
    Core::ThreadEventQueue::current().process();
    fprintf(stderr, "current-request-control: upstream-client=verified factory=verified network-owner=embedding ui-owner=worker site-binding=enforced cookies=round-trip hsts=first-header storage-before-response=verified credential-omission=verified cancelled-cookie=ignored client-retirement=verified control-eof=cancelled-source shutdown=joined\n");
    return 0;
}
