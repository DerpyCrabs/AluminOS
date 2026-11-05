// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/OwnPtr.h>
#include <AK/RefPtr.h>
#include <AK/Time.h>

namespace AluminOS {
// A service owns its connections and VM resources on its component thread.
// shutdown() runs after that thread's event loop stops, before TLS teardown.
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
