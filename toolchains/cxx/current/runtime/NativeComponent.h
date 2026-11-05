// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/OwnPtr.h>
#include <AK/RefPtr.h>
#include <AK/Time.h>

namespace Core { class WeakEventLoopReference; }

namespace AluminOS {
// A service owns its connections and VM resources on its component thread.
// shutdown() runs on that owner after service callbacks return. Hosted services
// leave the embedding loop running; dedicated workers then tear down their TLS.
class ComponentService {
public:
    AK_ALLOC_WITH_KMALLOC;
    virtual ~ComponentService() = default;
    virtual void shutdown() = 0;
};
class ComponentState;
class NativeComponent {
    AK_MAKE_NONCOPYABLE(NativeComponent);
    AK_MAKE_NONMOVABLE(NativeComponent);
public:
    AK_ALLOC_WITH_KMALLOC;
    using InitResult = ErrorOr<NonnullOwnPtr<ComponentService>>;
    using Initializer = Function<InitResult()>;
    static ErrorOr<NonnullOwnPtr<NativeComponent>> start(Initializer, size_t stack_size);
    // The embedding keeps the target loop alive until the service has stopped.
    // The caller must belong to another owner, which receives exit notifications.
    static ErrorOr<NonnullOwnPtr<NativeComponent>> start_on_loop(NonnullRefPtr<Core::WeakEventLoopReference>, Initializer);
    static void request_exit(int status);
    // Capture during service initialization. Invoke on that service's owner;
    // unlike request_exit(), this also identifies a hosted service among peers.
    static Function<void(int)> exit_handler();
    ~NativeComponent();
    void on_exit(Function<void(int)>);
    void request_stop();
    ErrorOr<int> join(AK::Duration timeout);
    bool finished() const;
private:
    explicit NativeComponent(NonnullRefPtr<ComponentState>);
    NonnullRefPtr<ComponentState> m_state;
};
}
