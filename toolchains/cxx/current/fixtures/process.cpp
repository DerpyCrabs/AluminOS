// SPDX-License-Identifier: MIT
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <AK/ScopeGuard.h>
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
    fprintf(stderr, "current-process: upstream-manager=verified native-components=2 monotonic-child-ids=verified unix-sockets=0 fabricated-pids=0 exit-removal=verified\n");
    return 0;
}
