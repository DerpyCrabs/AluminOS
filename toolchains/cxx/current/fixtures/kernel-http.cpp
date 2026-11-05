// SPDX-License-Identifier: MIT
#include "../services/KernelHttpBackend.h"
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
void assert_owner() { VERIFY(root.is_current_thread()); }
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
uint32_t current_kernel_http_probe()
{
    using AluminOS::KernelHttpBackend;
    KernelHttpBackend backend({ assert_owner, start, pause, cancel });
    VERIFY(backend.supports_protocol("https"sv) && !backend.supports_protocol("http"sv));
    AluminOS::NativeHttpRequest request { "GET", URL::Parser::basic_parse("https://example.invalid/body"sv).value(),
        { { "X-Test", "value" } }, {}, HTTP::CacheMode::NoStore, {} };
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
    fprintf(stderr, "current-kernel-http: driver=scripted descriptors=verified borrowed-body=verified owned-headers=verified callback-destruction=safe late-events=ignored rejected-admission=verified pause-failure=deferred terminal-race=verified\n");
    return 0;
}
