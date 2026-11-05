// SPDX-License-Identifier: MIT
#include "NativeComponent.h"
#include <AK/AtomicRefCounted.h>
#include <AK/ScopeGuard.h>
#include <AK/ThreadID.h>
#include <LibCore/EventLoop.h>
#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <time.h>

namespace AluminOS {
class ComponentState : public AtomicRefCounted<ComponentState> {
public:
    explicit ComponentState(NativeComponent::Initializer init)
        : initializer(move(init)), owner_loop(Core::EventLoop::current_weak())
    {
        VERIFY(pthread_mutex_init(&mutex, nullptr) == 0);
        pthread_condattr_t attr;
        VERIFY(pthread_condattr_init(&attr) == 0);
        VERIFY(pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0);
        VERIFY(pthread_cond_init(&done, &attr) == 0);
        VERIFY(pthread_condattr_destroy(&attr) == 0);
    }
    ~ComponentState()
    {
        VERIFY(!callback);
        VERIFY(pthread_cond_destroy(&done) == 0);
        VERIFY(pthread_mutex_destroy(&mutex) == 0);
    }
    void assert_owner() const { VERIFY(owner.is_current_thread()); }
    NativeComponent::Initializer initializer; // Transferred to the worker at start.
    NonnullRefPtr<Core::WeakEventLoopReference> owner_loop;
    RefPtr<Core::WeakEventLoopReference> worker_loop;
    AK::ThreadID owner { AK::ThreadID::current() };
    Function<void(int)> callback; // Read/moved/destroyed only by the owner.
    pthread_mutex_t mutex;
    pthread_cond_t done;
    pthread_t thread {};
    bool stopping { false }, completed { false }, joined { false };
    int status { 0 };
};
NativeComponent::NativeComponent(NonnullRefPtr<ComponentState> state) : m_state(move(state)) { }
ErrorOr<NonnullOwnPtr<NativeComponent>> NativeComponent::start(Initializer initialize, size_t stack_size)
{
    if (stack_size < PTHREAD_STACK_MIN) return Error::from_errno(EINVAL);
    auto state = adopt_ref(*new ComponentState(move(initialize)));
    pthread_attr_t attr;
    int result = pthread_attr_init(&attr);
    if (result) return Error::from_errno(result);
    ScopeGuard destroy_attr = [&] { VERIFY(pthread_attr_destroy(&attr) == 0); };
    result = pthread_attr_setstacksize(&attr, stack_size);
    if (result) return Error::from_errno(result);
    // The extra reference belongs to the new thread, including its exit path.
    state->ref();
    result = pthread_create(&state->thread, &attr, [](void* pointer) -> void* {
        auto state = adopt_ref(*static_cast<ComponentState*>(pointer));
        int status = 0;
        {
            Core::EventLoop loop;
            VERIFY(pthread_mutex_lock(&state->mutex) == 0);
            state->worker_loop = Core::EventLoop::current_weak();
            bool stopping = state->stopping;
            VERIFY(pthread_mutex_unlock(&state->mutex) == 0);
            auto initialize = move(state->initializer);
            if (!stopping) {
                auto service = initialize();
                if (service.is_error()) status = service.error().is_errno() ? service.error().code() : EIO;
                else {
                    // A stop posted while initialize() ran is already queued.
                    status = loop.exec();
                    service.value()->shutdown();
                }
            }
            VERIFY(pthread_mutex_lock(&state->mutex) == 0);
            state->worker_loop = nullptr;
            VERIFY(pthread_mutex_unlock(&state->mutex) == 0);
        }
        VERIFY(pthread_mutex_lock(&state->mutex) == 0);
        state->status = status;
        state->completed = true;
        VERIFY(pthread_cond_broadcast(&state->done) == 0);
        VERIFY(pthread_mutex_unlock(&state->mutex) == 0);
        if (auto owner = state->owner_loop->take(); owner) {
            owner->deferred_invoke([state, status] {
                state->assert_owner();
                auto callback = move(state->callback);
                if (callback) callback(status);
            });
        }
        return nullptr;
    }, state.ptr());
    if (result) { state->unref(); return Error::from_errno(result); }
    return adopt_own(*new NativeComponent(move(state)));
}
NativeComponent::~NativeComponent()
{
    m_state->assert_owner();
    m_state->callback = nullptr;
    request_stop();
    // Owned component teardown is cooperative. A stuck service is reported as
    // failure; it must never be detached and freed while executing its code.
    MUST(join(AK::Duration::from_seconds(2)));
}
void NativeComponent::on_exit(Function<void(int)> callback)
{
    m_state->assert_owner();
    m_state->callback = move(callback);
    if (finished()) {
        // Registering after completion is supported. If the worker's delivery
        // is still queued, moving the callback makes the two notifications idempotent.
        Core::EventLoop::current().deferred_invoke([state = m_state] {
            state->assert_owner();
            auto callback = move(state->callback);
            if (callback) callback(state->status);
        });
    }
}
void NativeComponent::request_stop()
{
    m_state->assert_owner();
    VERIFY(pthread_mutex_lock(&m_state->mutex) == 0);
    m_state->stopping = true;
    auto worker = m_state->worker_loop;
    VERIFY(pthread_mutex_unlock(&m_state->mutex) == 0);
    if (worker) {
        if (auto loop = worker->take(); loop)
            loop->deferred_invoke([] { Core::EventLoop::current().quit(0); });
    }
}
bool NativeComponent::finished() const
{
    VERIFY(pthread_mutex_lock(&m_state->mutex) == 0);
    bool value = m_state->completed;
    VERIFY(pthread_mutex_unlock(&m_state->mutex) == 0);
    return value;
}
ErrorOr<int> NativeComponent::join(AK::Duration timeout)
{
    m_state->assert_owner();
    if (timeout < AK::Duration {}) return Error::from_errno(EINVAL);
    timespec time {};
    if (clock_gettime(CLOCK_MONOTONIC, &time) != 0) return Error::from_errno(errno);
    auto ns = u64(time.tv_sec) * 1000000000 + time.tv_nsec;
    auto duration = u64(timeout.to_nanoseconds());
    if (ns + duration < ns) return Error::from_errno(EOVERFLOW);
    ns += duration;
    timespec deadline { time_t(ns / 1000000000), long(ns % 1000000000) };
    VERIFY(pthread_mutex_lock(&m_state->mutex) == 0);
    while (!m_state->completed) {
        int result = pthread_cond_timedwait(&m_state->done, &m_state->mutex, &deadline);
        if (result && !(result == ETIMEDOUT && m_state->completed)) {
            VERIFY(pthread_mutex_unlock(&m_state->mutex) == 0);
            return Error::from_errno(result);
        }
    }
    auto status = m_state->status;
    VERIFY(pthread_mutex_unlock(&m_state->mutex) == 0);
    if (!m_state->joined) {
        int result = pthread_join(m_state->thread, nullptr);
        if (result) return Error::from_errno(result);
        m_state->joined = true;
    }
    return status;
}
}
