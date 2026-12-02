// SPDX-License-Identifier: MIT
#include <AK/ScopeGuard.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibIPC/Transport.h>
#include <LibRequests/WebSocket.h>
#include <LibJS/Runtime/VM.h>
#include <LibURL/Parser.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/HTML/Scripting/Agent.h>
#include <LibWeb/Fetch/Fetching/Fetching.h>
#include <LibFetch/Fetch/Fetching/FetchEngine.h>
#include <LibFetch/Fetch/Engine/NetworkTransportHandle.h>
#include <LibWeb/Loader/LoadRequest.h>
#include <LibWeb/Loader/ResourceLoader.h>
#include <LibWeb/Platform/EventLoopPlugin.h>
#include <stdio.h>

uint32_t current_loader_probe()
{
    Web::Platform::EventLoopPlugin plugin;
    Web::Platform::EventLoopPlugin::install(plugin);
    // A consumer deliberately outlives the VM. Cancellation must release its
    // GC captures immediately, even if the deferred cleanup event is discarded.
    RefPtr<Web::Fetch::Engine::NetworkTransportHandle> retained;
    auto pair = MUST(IPC::Transport::create_paired());
    auto peer = MUST(pair.remote_handle.create_transport());
    auto client = MUST(try_make_ref_counted<Requests::RequestClient>(move(pair.local), 42));
    unsigned callbacks = 0;
    RefPtr<Requests::WebSocket> socket;
    RefPtr<Requests::Request> direct;
    {
        Web::Bindings::initialize_agent(Web::HTML::AgentType::SimilarOriginWindow);
        auto& agent = Web::HTML::surrounding_agent();
        agent.fetch_executor = Web::Fetch::Fetching::create_inline_fetch_executor(agent.network_activity_observers);
        ScopeGuard shutdown = [] { Web::Bindings::shutdown_main_thread_vm(); };
        auto& heap = Web::Bindings::main_thread_vm().heap();
        Web::ResourceLoader::initialize(heap);
        Web::ResourceLoader::the().set_client({}, client);
        auto headers = HTTP::HeaderList::create();
        socket = client->websocket_connect(URL::Parser::basic_parse("wss://example.invalid/shutdown"sv).value(), {}, {}, {}, {}, *headers);
        socket->on_open = [capture = GC::make_root(GC::create_function(heap, [] {})), &callbacks] { ++callbacks; };
        client->resolve_host("example.invalid", [capture = GC::make_root(GC::create_function(heap, [] {})), &callbacks](Vector<ByteString>) { ++callbacks; });
        direct = client->start_request("GET", URL::Parser::basic_parse("https://example.invalid/direct"sv).value(), HTTP::Cookie::SameSiteContext::same_site());
        direct->on_requires_network = [capture = GC::make_root(GC::create_function(heap, [] {})), &callbacks] { ++callbacks; };
        Web::LoadRequest request(headers);
        request.set_url(URL::Parser::basic_parse("https://example.invalid/owner-shutdown"sv));
        retained = Web::ResourceLoader::the().load(request,
            GC::make_root(GC::create_function(heap, [&](Web::Fetch::Engine::NetworkTransportHandle*, HTTP::HeaderList const&, Optional<u32>, Optional<String> const&, Optional<Core::ImmutableBytes>, Optional<u64>, Requests::CacheState) { ++callbacks; })),
            GC::make_root(GC::create_function(heap, [&](Requests::ResponseData) { ++callbacks; })),
            GC::make_root(GC::create_function(heap, [&](Core::ImmutableBytes) { ++callbacks; })),
            GC::make_root(GC::create_function(heap, [&](bool, Requests::RequestTimingInfo const&, Optional<StringView>) { ++callbacks; })));
        if (!retained || !client->is_open()) return 117;
    }
    if (Web::ResourceLoader::is_initialized() || client->is_open() || callbacks) return 118;
    if (socket->on_open || socket->ready_state() != Requests::WebSocket::ReadyState::Closed) return 119;
    if (direct->on_requires_network) return 120;
    direct->stop();
    direct = nullptr;
    retained->stop();
    retained = nullptr;
    Core::ThreadEventQueue::current().discard_pending_events();
    Web::ResourceLoader::shutdown(); // Idempotent with no VM installed.
    fprintf(stderr, "current-loader: active-request=cancelled client=closed websocket=closed dns=cancelled retained-handle=outlived-vm gc-captures=released callbacks=0\n");
    return 0;
}
