// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/Function.h>
#include <AK/JsonValue.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/RefPtr.h>
#include <AluminOSNativeRuntime/NativeComponent.h>

namespace AluminOS {
class NativeActionsConnection;
// UI-owned bounded command channel. The executor runs on the embedding/OS loop;
// results run on the creating UI loop. Capabilities are supplied by trusted UI
// code, never taken from script arguments. The executor validates their rights.
class NativeActions {
public:
    AK_ALLOC_WITH_KMALLOC;
    using Executor = Function<ErrorOr<JsonValue>(u64 capability, StringView, JsonValue)>;
    using Completion = Function<void(int, JsonValue)>;
    static ErrorOr<NonnullOwnPtr<NativeActions>> create(NonnullRefPtr<Core::WeakEventLoopReference>, Executor);
    ~NativeActions();
    // At most 32 unanswered requests; rejection retains no callback or payload.
    ErrorOr<void> invoke(u64 capability, String name, JsonValue, Completion);
    // Cancels local callbacks and joins the service. Admitted actions may have
    // executed already; shutdown does not roll back their effects.
    void shutdown();
private:
    NativeActions(NonnullRefPtr<NativeActionsConnection>, NonnullOwnPtr<NativeComponent>);
    RefPtr<NativeActionsConnection> m_connection;
    OwnPtr<NativeComponent> m_service;
};
}
