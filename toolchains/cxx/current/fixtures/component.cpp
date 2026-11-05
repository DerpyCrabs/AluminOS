// SPDX-License-Identifier: MIT
#include <AluminOSNativeRuntime/NativeComponent.h>
#include <LibCore/EventLoop.h>
#include <LibCore/ThreadEventQueue.h>
#include <LibCore/Timer.h>
#include <errno.h>
#include <pthread.h>
#include <stdio.h>

namespace {
struct Counts { unsigned created { 0 }, stopped { 0 }, destroyed { 0 }; };
class Service final : public AluminOS::ComponentService {
public:
    Service(Counts& counts, bool exit_on_timer) : m_counts(counts), m_owner(pthread_self())
    {
        ++m_counts.created;
        if (exit_on_timer) {
            m_timer = Core::Timer::create_single_shot(AK::Duration::from_nanoseconds(333333), [exit = AluminOS::NativeComponent::exit_handler()] { exit(7); });
            m_timer->start();
        }
    }
    void shutdown() override
    {
        VERIFY(pthread_equal(pthread_self(), m_owner) && !m_stopped);
        m_stopped = true;
        ++m_counts.stopped;
        if (m_timer) m_timer->stop();
    }
    ~Service() override
    {
        VERIFY(pthread_equal(pthread_self(), m_owner) && m_stopped);
        ++m_counts.destroyed;
    }
private:
    Counts& m_counts;
    pthread_t m_owner;
    bool m_stopped { false };
    RefPtr<Core::Timer> m_timer;
};
class HostedDriver final : public AluminOS::ComponentService {
public:
    HostedDriver(NonnullRefPtr<Core::WeakEventLoopReference> target, Counts& counts)
    {
        m_peer = MUST(AluminOS::NativeComponent::start_on_loop(target, [&]() -> AluminOS::NativeComponent::InitResult {
            return make<Service>(counts, false);
        }));
        m_child = MUST(AluminOS::NativeComponent::start_on_loop(move(target), [&]() -> AluminOS::NativeComponent::InitResult {
            return make<Service>(counts, true);
        }));
        m_child->on_exit([this](int status) {
            VERIFY(status == 7);
            m_child = nullptr;
            VERIFY(!m_peer->finished());
            m_peer->request_stop();
            VERIFY(MUST(m_peer->join(AK::Duration::from_seconds(2))) == 0);
            m_peer = nullptr;
            AluminOS::NativeComponent::request_exit(0);
        });
    }
    void shutdown() override
    {
        if (m_child) {
            m_child->request_stop();
            MUST(m_child->join(AK::Duration::from_seconds(2)));
            m_child = nullptr;
        }
        if (m_peer) {
            m_peer->request_stop();
            MUST(m_peer->join(AK::Duration::from_seconds(2)));
            m_peer = nullptr;
        }
    }
private:
    OwnPtr<AluminOS::NativeComponent> m_child;
    OwnPtr<AluminOS::NativeComponent> m_peer;
};
}
uint32_t current_component_probe()
{
    using AluminOS::NativeComponent;
    using AluminOS::ComponentService;
    auto owner = pthread_self();
    Counts counts;
    auto create = [&]() -> ErrorOr<NonnullOwnPtr<ComponentService>> { return make<Service>(counts, true); };
    if (!NativeComponent::start([&] { return create(); }, 1).is_error()) return 102;
    {
        auto component = MUST(NativeComponent::start(move(create), 2 * MiB));
        if (MUST(component->join(AK::Duration::from_seconds(2))) != 7 || !component->finished()) return 103;
        unsigned callbacks = 0;
        // Late callback registration races with the already queued exit notice.
        component->on_exit([&](int status) { VERIFY(pthread_equal(pthread_self(), owner) && status == 7); ++callbacks; });
        Core::ThreadEventQueue::current().process();
        if (callbacks != 1 || counts.created != 1 || counts.stopped != 1 || counts.destroyed != 1) return 104;
    }
    unsigned cancelled_callback = 0;
    {
        bool ready = false, expired = false;
        auto owner_loop = Core::EventLoop::current_weak();
        auto component = MUST(NativeComponent::start([&, owner_loop]() -> ErrorOr<NonnullOwnPtr<ComponentService>> {
            auto service = make<Service>(counts, false);
            auto loop = owner_loop->take();
            VERIFY(loop);
            loop->deferred_invoke([&] { ready = true; });
            return service;
        }, 2 * MiB));
        component->on_exit([&](int) { ++cancelled_callback; });
        auto watchdog = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        watchdog->start();
        while (!ready && !expired) Core::EventLoop::current().pump();
        watchdog->stop();
        if (!ready || expired) return 109;
        auto pending = component->join({});
        if (!pending.is_error() || pending.error().code() != ETIMEDOUT) return 105;
        component->request_stop();
        if (MUST(component->join(AK::Duration::from_seconds(2))) != 0) return 106;
        // Destruction cancels the owner's queued notice before it is dispatched.
    }
    Core::ThreadEventQueue::current().process();
    if (cancelled_callback || counts.created != 2 || counts.created != counts.stopped || counts.created != counts.destroyed) return 107;
    {
        auto component = MUST(NativeComponent::start([]() -> ErrorOr<NonnullOwnPtr<ComponentService>> { return Error::from_errno(ENOTSUP); }, 2 * MiB));
        if (MUST(component->join(AK::Duration::from_seconds(2))) != ENOTSUP) return 108;
    }
    Core::ThreadEventQueue::current().process();
    {
        auto same_owner = NativeComponent::start_on_loop(Core::EventLoop::current_weak(), []() -> NativeComponent::InitResult { VERIFY_NOT_REACHED(); });
        if (!same_owner.is_error() || same_owner.error().code() != EDEADLK) return 114;
        auto target = Core::EventLoop::current_weak();
        auto parent = MUST(NativeComponent::start([target, &counts]() -> NativeComponent::InitResult {
            return make<HostedDriver>(target, counts);
        }, 2 * MiB));
        bool expired = false;
        auto timeout = Core::Timer::create_single_shot(AK::Duration::from_seconds(2), [&] { expired = true; });
        timeout->start();
        // The root owner stays available while its UI helper owns a hosted
        // service on it. Blocking join here would deadlock that dependency.
        while (!parent->finished() && !expired) Core::EventLoop::current().pump();
        timeout->stop();
        if (expired || MUST(parent->join(AK::Duration::from_seconds(2))) != 0) return 115;
    }
    Core::ThreadEventQueue::current().process();
    if (counts.created != 4 || counts.stopped != 4 || counts.destroyed != 4) return 116;
    fprintf(stderr, "current-component: native-owner=verified hosted-owner=verified concurrent-hosted=verified independent-exit=verified service-shutdown=verified exit-notice=exactly-once cancelled-notice=verified init-failure=reported join-timeout=reported\n");
    return 0;
}
