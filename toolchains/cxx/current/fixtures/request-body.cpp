// SPDX-License-Identifier: MIT
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <AK/Atomic.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibRequests/RequestClient.h>
#include <LibRequests/Request.h>
#include <LibURL/Parser.h>
#include <RequestServer/RequestClientEndpoint.h>
#include <RequestServer/RequestServerEndpoint.h>
#include <stdio.h>
namespace {
struct Observed { unsigned mode; AK::Atomic<unsigned> sent { 0 }, credits { 0 }; AK::Atomic<uintptr_t> locations[10] {}; };
class Server final : public IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint> {
public:
    Server(NonnullOwnPtr<IPC::Transport> transport, Observed& observed)
        : IPC::ConnectionToServer<RequestServerEndpoint, RequestClientEndpoint>(*this, move(transport)), m_observed(observed) { }
private:
    void fill() {
        while (m_outstanding < (m_observed.mode == 2 ? 5u : 4u) && m_sent < 10) {
            auto bytes = MUST(Core::AnonymousBuffer::create_with_size(64 * KiB));
            memset(bytes.data<void>(), m_sent + 1, bytes.size());
            m_observed.locations[m_sent].store(reinterpret_cast<uintptr_t>(bytes.data<void>()));
            async_native_body_chunk(*m_id, move(bytes), 64 * KiB);
            ++m_outstanding; ++m_sent; m_observed.sent.store(m_sent);
        }
        if (m_sent == 10 && !m_finished) {
            m_finished = true;
            async_request_finished(*m_id, (m_observed.mode == 3 ? 11 : 10) * 64 * KiB, {}, {});
        }
    }
    void die() override { AluminOS::NativeComponent::request_exit(0); }
    Messages::RequestServer::IsSupportedProtocolResponse is_supported_protocol(ByteString protocol) override { return { true }; }
    Messages::RequestServer::GetClientIdResponse get_client_id() override { return { 71 }; }
    void resolve_canonical_url_policy(u64, u64, bool, bool) override { VERIFY_NOT_REACHED(); }
    void resolve_request_header_policy(u64, u64, bool, bool) override { VERIFY_NOT_REACHED(); }
    void resolve_response_header_policy(u64, u64, u8, bool) override { VERIFY_NOT_REACHED(); }
    void start_request(u64 request_id, ByteString, URL::URL url, Vector<HTTP::Header>, ByteBuffer,
        HTTP::CacheMode, Optional<HTTP::NetworkIsolationKey>, HTTP::Cookie::IncludeCredentials,
        bool, Optional<u32>, bool, u64, HTTP::Cookie::SameSiteContext, bool, u8) override
    {
        VERIFY(!m_id.has_value());
        m_id = request_id;
        async_headers_became_available(request_id, url, {}, 200, {}, Requests::CacheState::NotCached, "HTTP/1.1"sv, {}, {});
        fill();
    }
    void adopt_request(int, u64, u64, bool, Optional<int>) override { VERIFY_NOT_REACHED(); }
    void release_request_transfer_lease(int source_client_id, u64 source_request_id) override { VERIFY_NOT_REACHED(); }
    void native_body_consumed(u64 request_id) override { VERIFY(m_id == request_id && m_outstanding); --m_outstanding;
        m_observed.credits.fetch_add(1); if (!m_stopped) fill(); }
    Messages::RequestServer::StopRequestResponse stop_request(u64 request_id) override { m_stopped = true; return { true }; }
    Messages::RequestServer::ExportRequestResponse export_request(u64 request_id) override { VERIFY_NOT_REACHED(); }
    void import_request(u64 request_id, Requests::ExportedRequest exported_request, bool create_transfer_lease) override { VERIFY_NOT_REACHED(); }
    void ensure_connection(u64 request_id, URL::URL url, ::RequestServer::CacheLevel cache_level) override { VERIFY_NOT_REACHED(); }
    void resolve_host(u64 lookup_id, ByteString host) override { VERIFY_NOT_REACHED(); }
    void resolve_websocket_canonical_policy(u64, u64, bool) override { VERIFY_NOT_REACHED(); }
    void websocket_connect(u64, URL::URL, Optional<HTTP::NetworkIsolationKey>, ByteString,
        Vector<ByteString>, Vector<ByteString>, Vector<HTTP::Header>, u64, HTTP::Cookie::SameSiteContext, u8) override { VERIFY_NOT_REACHED(); }
    void websocket_send(u64 websocket_id, bool is_text, ByteBuffer data) override { VERIFY_NOT_REACHED(); }
    void websocket_send_shared(u64 websocket_id, bool is_text, Core::AnonymousBuffer data) override { VERIFY_NOT_REACHED(); }
    void websocket_close(u64 websocket_id, u16 code, ByteString reason) override { VERIFY_NOT_REACHED(); }
    Observed& m_observed;
    Optional<u64> m_id;
    unsigned m_outstanding { 0 }, m_sent { 0 };
    bool m_finished { false }, m_stopped { false };
};
class Service final : public AluminOS::ComponentService {
public:
    Service(NonnullOwnPtr<IPC::Transport> transport, Observed& observed)
        : m_connection(adopt_ref(*new Server(move(transport), observed))) { }
    void shutdown() override { m_connection->shutdown(); m_connection = nullptr; }
private:
    RefPtr<Server> m_connection;
};
}
static void run_body_case(unsigned mode)
{
    Observed observed { mode };
    auto pair = MUST(IPC::Transport::create_paired());
    auto server = MUST(AluminOS::NativeComponent::start([handle = move(pair.remote_handle), &observed]() mutable -> AluminOS::NativeComponent::InitResult {
        return make<Service>(TRY(handle.create_transport()), observed);
    }, 2 * MiB));
    RefPtr<Requests::RequestClient> client = MUST(try_make_ref_counted<Requests::RequestClient>(move(pair.local), 71));
    auto request = client->start_request("GET", URL::Parser::basic_parse("https://example.invalid/stream"sv).value(), HTTP::Cookie::SameSiteContext::same_site());
    VERIFY(request);
    size_t received = 0;
    bool finished = false, cancelled = false, expired = false;
    request->set_unbuffered_request_callbacks([](auto...) {}, [&](Requests::ResponseData data) {
        VERIFY(reinterpret_cast<uintptr_t>(data.bytes().data()) == observed.locations[received / (64 * KiB)].load() + received % (64 * KiB));
        for (auto byte : data.bytes()) { VERIFY(byte == received / (64 * KiB) + 1); ++received; }
        if (mode == 1 && received == 12345) { VERIFY(request->stop()); cancelled = true; }
    }, [](auto) { VERIFY_NOT_REACHED(); }, [&](u64 total, auto const&, auto error) {
        if (mode == 2 || mode == 3) VERIFY(error.has_value() && received == (mode == 2 ? 4 : 10) * 64 * KiB);
        else VERIFY(!error.has_value() && total == 10 * 64 * KiB && received == total);
        finished = true;
    });
    request->set_body_delivery_paused(true);
    unsigned phase = 0;
    auto timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(5), [&] {
        if (mode == 2) {
            if (!client->is_open()) request->resume_body_delivery();
            return;
        }
        if (phase == 0 && observed.sent.load() == 4) {
            VERIFY(received == 0 && observed.credits.load() == 0 && !finished);
            ++phase; request->resume_body_delivery_up_to(12345);
        } else if (phase == 1 && received == 12345) {
            VERIFY(observed.sent.load() == 4 && observed.credits.load() == 0 && !finished);
            ++phase; request->resume_body_delivery();
        }
    });
    auto watchdog = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
    timer->start(); watchdog->start();
    while (!finished && !cancelled && !expired) Core::EventLoop::current().pump();
    timer->stop(); watchdog->stop();
    VERIFY(!expired);
    if (mode == 0) VERIFY(finished && phase == 2 && observed.sent.load() == 10);
    else if (mode == 1) VERIFY(cancelled && !finished && received == 12345 && observed.sent.load() == 4 && observed.credits.load() == 0);
    else if (mode == 2) VERIFY(finished && !client->is_open() && observed.sent.load() == 5);
    else VERIFY(finished && !client->is_open() && phase == 2 && received == 10 * 64 * KiB);
    request = nullptr;
    client->shutdown_for_owner(); client = nullptr;
    VERIFY(MUST(server->join(AK::Duration::from_seconds(2))) == 0);
    Core::ThreadEventQueue::current().process();
}
uint32_t current_request_body_probe()
{
    for (unsigned mode = 0; mode < 4; ++mode) run_body_case(mode);
    fprintf(stderr, "current-request-body: shared-chunks=verified credits=bounded pause=verified partial-resume=verified ordered-bytes=verified cancel-in-callback=verified over-credit=rejected wrong-total=rejected finish-after-drain=verified owner-shutdown=joined\n");
    return 0;
}
