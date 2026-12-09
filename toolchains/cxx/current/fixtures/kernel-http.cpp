// SPDX-License-Identifier: MIT
#include "../services/KernelHttpBackend.h"
#include "../services/OwnerHttpBackend.h"
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <AK/ThreadID.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibURL/Parser.h>
#include <stdio.h>

namespace {
AK::ThreadID const root = AK::ThreadID::current();
u64 last_id;
unsigned starts, cancels, pauses;
u32 start_status, pause_status;
bool paused;
Vector<u64> observed_starts, observed_finishes;
void assert_owner() { VERIFY(root.is_current_thread()); }
void observed_finish(u64 view, u64 request)
{
    assert_owner();
    VERIFY(view == 77 && observed_starts.contains_slow(request) && !observed_finishes.contains_slow(request));
    observed_finishes.append(request);
}
AluminOS::KernelHttpBackend::Observation observe(u64 page, u64 request, URL::URL const& url)
{
    assert_owner();
    VERIFY(page == 42 && url.serialize() == "https://example.invalid/body"sv);
    observed_starts.append(request);
    return {77, observed_finish};
}
u32 start(AluminosBrowserRequest const* request)
{
    assert_owner();
    VERIFY(request->id > last_id);
    last_id = request->id;
    VERIFY(StringView(reinterpret_cast<char const*>(request->method.data), request->method.size) == "GET"sv);
    VERIFY(StringView(reinterpret_cast<char const*>(request->url.data), request->url.size) == "https://example.invalid/body"sv);
    VERIFY(request->header_count == 1 && request->headers[0].value.size == 5 && request->body.size == 0);
    VERIFY(request->cache_mode == static_cast<u32>(HTTP::CacheMode::NoStore));
    ++starts; paused = true;
    return start_status;
}
u32 pause(u64 id, u32 value) { assert_owner(); VERIFY(id == last_id && value <= 1); paused = value; ++pauses; return pause_status; }
void cancel(u64 id) { assert_owner(); VERIFY(id == last_id); ++cancels; }
}
static void owner_case(unsigned mode)
{
    using AluminOS::KernelHttpBackend;
    KernelHttpBackend backend({ assert_owner, start, pause, cancel });
    backend.set_observer(observe);
    auto owner = Core::EventLoop::current_weak();
    start_status = mode == 3 ? ALUMINOS_BROWSER_NETWORK_UNSUPPORTED : 0;
    pause_status = 0;
    auto initial_starts = starts;
    bool sent = false;
    auto source = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1), [&] {
        if (mode == 3 || mode == 4 || sent || starts == initial_starts || paused) return;
        sent = true;
        KernelHttpBackend::headers(last_id, 200, nullptr, 0);
        u8 bytes[64 * KiB]; memset(bytes, 0x5a, sizeof(bytes));
        auto count = mode == 2 ? 5u : 3u;
        for (unsigned i = 0; i < count; ++i) {
            memset(bytes, static_cast<int>(0x5a + (mode == 5 ? i : 0)), sizeof(bytes));
            KernelHttpBackend::body(last_id, { bytes, sizeof(bytes) });
        }
        memset(bytes, 0, sizeof(bytes)); // Cross-owner delivery must own the borrowed bytes.
        KernelHttpBackend::finish(last_id, 0);
    });
    auto worker = MUST(AluminOS::NativeComponent::start([&, owner]() -> AluminOS::NativeComponent::InitResult {
        auto client_owner = AK::ThreadID::current();
        OwnPtr<AluminOS::OwnerHttpBackend> proxy = MUST(AluminOS::OwnerHttpBackend::create(owner, backend));
        AluminOS::NativeHttpRequest request { "GET", URL::Parser::basic_parse("https://example.invalid/body"sv).value(),
            { { "X-Test", "value" } }, {}, HTTP::CacheMode::NoStore, {}, 42 };
        bool headers = false, done = false, expired = false, client_paused = false;
        size_t received = 0;
        unsigned chunk_index = 0;
        OwnPtr<AluminOS::NativeHttpOperation> operation;
        RefPtr<Core::Timer> resume_timer;
        operation = MUST(proxy->start(request, {
            [&](u32 status, auto) { VERIFY(client_owner.is_current_thread() && status == 200); headers = true; },
            [&](ReadonlyBytes bytes) {
                VERIFY(client_owner.is_current_thread() && headers && !client_paused);
                u8 expected = static_cast<u8>(0x5a + (mode == 5 ? chunk_index : 0));
                for (auto byte : bytes) VERIFY(byte == expected);
                received += bytes.size();
                ++chunk_index;
                if (mode == 1) { operation = nullptr; done = true; }
                else if (mode == 5 && chunk_index < 3) {
                    client_paused = true;
                    operation->pause(true);
                    resume_timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(15), [&] {
                        client_paused = false;
                        operation->pause(false);
                    });
                    resume_timer->start();
                }
            },
            [&](auto error) {
                VERIFY(client_owner.is_current_thread() && !client_paused && mode != 1 && mode != 4);
                VERIFY(error.has_value() == (mode == 2 || mode == 3));
                if (mode == 0 || mode == 5) VERIFY(received == 192 * KiB);
                if (mode == 2) VERIFY(received <= 256 * KiB);
                if (mode == 3) VERIFY(received == 0 && !headers);
                operation = nullptr; done = true;
            }
        }));
        if (mode == 4) { operation = nullptr; done = true; }
        else operation->pause(false);
        auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        deadline->start();
        while (!done && !expired) Core::EventLoop::current().pump();
        VERIFY(!expired);
        if (resume_timer) resume_timer->stop();
        deadline->stop();
        proxy = nullptr;
        class Done final : public AluminOS::ComponentService { public: void shutdown() override { } };
        Core::deferred_invoke([] { AluminOS::NativeComponent::request_exit(0); });
        return make<Done>();
    }, 2 * MiB));
    bool expired = false;
    auto deadline = Core::Timer::create_single_shot(AK::Duration::from_seconds(4), [&] { expired = true; });
    deadline->start(); source->start();
    while (!worker->finished() && !expired) Core::EventLoop::current().pump();
    VERIFY(!expired && MUST(worker->join(AK::Duration::from_seconds(1))) == 0);
    source->stop(); deadline->stop();
    start_status = 0;
    VERIFY(observed_starts.size() == observed_finishes.size());
}
uint32_t current_kernel_http_probe()
{
    using AluminOS::KernelHttpBackend;
    KernelHttpBackend backend({ assert_owner, start, pause, cancel });
    backend.set_observer(observe);
    VERIFY(backend.supports_protocol("https"sv) && backend.supports_protocol("http"sv) && !backend.supports_protocol("ftp"sv));
    AluminOS::NativeHttpRequest request { "GET", URL::Parser::basic_parse("https://example.invalid/body"sv).value(),
        { { "X-Test", "value" } }, {}, HTTP::CacheMode::NoStore, {}, 42 };
    OwnPtr<AluminOS::NativeHttpOperation> operation;
    Vector<HTTP::Header> saved_headers;
    unsigned bodies = 0, finishes = 0;
    u8 body[] { 1, 2, 3 };
    char value[] = "value";
    AluminosBrowserHeader header { { reinterpret_cast<u8 const*>("X-Test"), 6 }, { reinterpret_cast<u8 const*>(value), 5 } };
    operation = MUST(backend.start(request, {
        [&](u32 status, Vector<HTTP::Header> headers) { VERIFY(status == 201); saved_headers = move(headers); },
        [&](ReadonlyBytes bytes) { VERIFY(bytes.data() == body && bytes.size() == 3); ++bodies; operation = nullptr; },
        [&](auto) { ++finishes; }
    }));
    VERIFY(paused && starts == 1);
    operation->pause(false); VERIFY(!paused && pauses == 1);
    KernelHttpBackend::headers(last_id, 201, &header, 1);
    value[0] = 'X'; VERIFY(saved_headers[0].value == "value");
    KernelHttpBackend::body(last_id, { body, sizeof(body) });
    VERIFY(!operation && bodies == 1 && cancels == 1);
    auto cancelled_id = last_id;
    KernelHttpBackend::headers(last_id, 201, &header, 1);
    KernelHttpBackend::body(last_id, { body, sizeof(body) });
    KernelHttpBackend::finish(last_id, 0);
    VERIFY(bodies == 1 && finishes == 0 && saved_headers[0].value == "value");

    operation = MUST(backend.start(request, {
        [](auto...) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); },
        [&](Optional<Requests::NetworkError> error) { VERIFY(!error.has_value()); ++finishes; operation = nullptr; }
    }));
    VERIFY(last_id > cancelled_id && paused);
    KernelHttpBackend::finish(cancelled_id, ALUMINOS_BROWSER_NETWORK_TLS);
    VERIFY(finishes == 0);
    KernelHttpBackend::finish(last_id, 0);
    VERIFY(!operation && finishes == 1 && cancels == 1);
    KernelHttpBackend::finish(last_id, 0); VERIFY(finishes == 1);

    start_status = ALUMINOS_BROWSER_NETWORK_UNSUPPORTED;
    auto rejected = backend.start(request, { [](auto...) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); } });
    VERIFY(rejected.is_error());
    VERIFY(observed_starts.size() == 2 && observed_finishes.size() == 2);
    KernelHttpBackend::finish(last_id, 0);
    start_status = 0;

    pause_status = ALUMINOS_BROWSER_NETWORK_TLS;
    operation = MUST(backend.start(request, {
        [](auto...) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); },
        [&](Optional<Requests::NetworkError> error) { VERIFY(error == Requests::NetworkError::SSLHandshakeFailed); ++finishes; operation = nullptr; }
    }));
    operation->pause(false);
    VERIFY(finishes == 1 && cancels == 2); // Failure may not call back inline.
    Core::ThreadEventQueue::current().process();
    VERIFY(finishes == 2 && !operation && cancels == 2);

    operation = MUST(backend.start(request, {
        [](auto...) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); }
    }));
    operation->pause(false); operation = nullptr;
    Core::ThreadEventQueue::current().process();
    VERIFY(cancels == 3); // Cancellation suppresses the deferred failure as well.

    pause_status = ALUMINOS_BROWSER_NETWORK_CANCELLED;
    operation = MUST(backend.start(request, {
        [](auto...) { VERIFY_NOT_REACHED(); }, [](auto) { VERIFY_NOT_REACHED(); },
        [&](Optional<Requests::NetworkError> error) { VERIFY(error == Requests::NetworkError::UnableToResolveHost); ++finishes; }
    }));
    operation->pause(true);
    Core::ThreadEventQueue::current().process();
    VERIFY(finishes == 2 && cancels == 3);
    KernelHttpBackend::finish(last_id, ALUMINOS_BROWSER_NETWORK_DNS);
    operation = nullptr;
    VERIFY(finishes == 3 && cancels == 3);
    VERIFY(observed_starts.size() == 5 && observed_finishes.size() == 5);
    for (unsigned mode = 0; mode < 6; ++mode) owner_case(mode);
    fprintf(stderr, "current-kernel-http: owner-handoff=verified handoff-cancel=verified handoff-bound=verified handoff-rejection=verified handoff-shutdown=joined handoff-pause=verified driver=scripted descriptors=verified borrowed-body=verified owned-headers=verified callback-destruction=safe late-events=ignored rejected-admission=verified pause-failure=deferred terminal-race=verified\n");
    return 0;
}
