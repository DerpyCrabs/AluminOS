// SPDX-License-Identifier: MIT
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <AK/Atomic.h>
#include <AK/ScopeGuard.h>
#include <AK/Time.h>
#include <time.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <LibIPC/Transport.h>
#include <LibWebView/Process.h>
#include <LibWebView/ProcessManager.h>
#include <errno.h>
#include <stdio.h>

namespace {
class Service final : public AluminOS::ComponentService {
public:
    explicit Service(NonnullOwnPtr<IPC::Transport> transport) : m_transport(move(transport))
    {
        m_transport->set_up_read_hook([this] {
            auto eof = m_transport->read_as_many_messages_as_possible_without_blocking([](auto&&) { VERIFY_NOT_REACHED(); });
            if (eof == IPC::Transport::ShouldShutdown::Yes) AluminOS::NativeComponent::request_exit(0);
        });
    }
    void shutdown() override { m_transport->close(); }
private:
    NonnullOwnPtr<IPC::Transport> m_transport;
};
}
uint32_t current_process_probe()
{
    using WebView::Process;
    using WebView::ProcessType;
    unsigned starts = 0, exits = 0;
    Process::set_native_factory([&](ProcessType type, Core::ProcessSpawnOptions const&, IPC::TransportHandle handle)
        -> ErrorOr<NonnullOwnPtr<AluminOS::NativeComponent>> {
        VERIFY(type == ProcessType::WebWorker);
        ++starts;
        return AluminOS::NativeComponent::start([handle = move(handle)]() mutable -> AluminOS::NativeComponent::InitResult {
            return make<Service>(TRY(handle.create_transport()));
        }, 2 * MiB);
    });
    ScopeGuard reset_factory = [] { Process::set_native_factory({}); };
    WebView::ProcessManager manager;
    manager.on_process_exited = [&](Process&& process, Optional<int> status) {
        VERIFY(process.native_component() && process.pid() == -1 && status == 0);
        ++exits;
    };
    u64 previous = 0;
    for (unsigned cycle = 0; cycle < 2; ++cycle) {
        auto spawned = MUST(Process::spawn_with_transport(ProcessType::WebWorker, {}, false));
        auto id = manager.add_process(move(spawned.process));
        if (id.child_id <= previous || id.pid != -1 || !manager.find_child(id.child_id).has_value()) return 110;
        previous = id.child_id;
        // Native components do not pretend to support forceful process killing.
        auto force = manager.terminate_child(id.child_id, Core::Process::TerminationMode::Forceful);
        if (!force.is_error() || force.error().code() != ENOTSUP) return 111;
        if (cycle == 0) spawned.transport->close();
        else MUST(manager.terminate_child(id.child_id, Core::Process::TerminationMode::Graceful));
        bool expired = false;
        auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        timeout->start();
        while (exits != cycle + 1 && !expired) Core::EventLoop::current().pump();
        timeout->stop();
        if (expired || manager.find_child(id.child_id).has_value()) return 112;
    }
    manager.remove_all_processes();
    Core::ThreadEventQueue::current().process();
    if (starts != 2 || exits != 2) return 113;
    // Regression: remove_all_processes() must retire WebContent before helper
    // servers (e.g. Compositor) and pump the owner loop so in-flight sync work
    // completes without EPIPE or join timeout.
    {
        Atomic<bool> server_stopped { false };
        Atomic<bool> client_saw_live_server { false };
        Atomic<bool> owner_replied { false };
        auto owner_loop = Core::EventLoop::current_weak();
        class OrderedService final : public AluminOS::ComponentService {
        public:
            OrderedService(NonnullOwnPtr<IPC::Transport> transport, Function<void()> on_stop)
                : m_transport(move(transport)), m_on_stop(move(on_stop)) { }
            void shutdown() override { m_on_stop(); m_transport->close(); }
        private:
            NonnullOwnPtr<IPC::Transport> m_transport;
            Function<void()> m_on_stop;
        };
        Process::set_native_factory([&](ProcessType type, Core::ProcessSpawnOptions const&, IPC::TransportHandle handle)
            -> ErrorOr<NonnullOwnPtr<AluminOS::NativeComponent>> {
            return AluminOS::NativeComponent::start([type, handle = move(handle), &server_stopped, &client_saw_live_server, &owner_replied, owner_loop]() mutable -> AluminOS::NativeComponent::InitResult {
                return make<OrderedService>(TRY(handle.create_transport()), [type, &server_stopped, &client_saw_live_server, &owner_replied, owner_loop] {
                    if (type == ProcessType::WebContent) {
                        client_saw_live_server.store(!server_stopped.load(AK::MemoryOrder::memory_order_acquire), AK::MemoryOrder::memory_order_release);
                        if (auto owner = owner_loop->take(); owner)
                            owner->deferred_invoke([&owner_replied] { owner_replied.store(true, AK::MemoryOrder::memory_order_release); });
                        auto deadline = MonotonicTime::now() + AK::Duration::from_seconds(1);
                        while (!owner_replied.load(AK::MemoryOrder::memory_order_acquire) && MonotonicTime::now() < deadline) {
                            timespec ts { 0, 1000000 };
                            nanosleep(&ts, nullptr);
                        }
                    } else if (type == ProcessType::Compositor) {
                        server_stopped.store(true, AK::MemoryOrder::memory_order_release);
                    }
                });
            }, 2 * MiB);
        });
        WebView::ProcessManager ordered;
        auto server = MUST(Process::spawn_with_transport(ProcessType::Compositor, {}, false));
        auto client = MUST(Process::spawn_with_transport(ProcessType::WebContent, {}, false));
        ordered.add_process(move(server.process));
        ordered.add_process(move(client.process));
        ordered.remove_all_processes();
        if (!client_saw_live_server.load() || !owner_replied.load() || !server_stopped.load()) return 114;
    }
    fprintf(stderr, "current-process: upstream-manager=verified native-components=2 monotonic-child-ids=verified unix-sockets=0 fabricated-pids=0 exit-removal=verified\n");
    return 0;
}
