// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Atomic.h>
#include <AK/AtomicRefCounted.h>
#include <AK/Optional.h>
#include <LibCore/EventLoop.h>
namespace AluminOS {
// Completion of producer teardown, not GPU idle: already transferred image
// leases remain with their consumers. Never infer completion from UI deletion.
class NativeRetirement final : public AtomicRefCounted<NativeRetirement> {
public:
    static NonnullRefPtr<NativeRetirement> create(u64 view)
    {
        VERIFY(view);
        return adopt_ref(*new NativeRetirement(view));
    }
    u64 view() const { return m_view; }
    Optional<int> outcome() const
    {
        auto status = m_status.load(AK::MemoryOrder::memory_order_acquire);
        if (status < 0) return {};
        return status;
    }
    void complete(int status)
    {
        VERIFY(status >= 0);
        VERIFY(m_status.exchange(status,AK::MemoryOrder::memory_order_acq_rel) == -1);
        if (auto owner = m_owner->take()) owner->deferred_invoke([] { });
    }
private:
    explicit NativeRetirement(u64 view) : m_view(view), m_owner(Core::EventLoop::current_weak()) { }
    u64 const m_view;
    NonnullRefPtr<Core::WeakEventLoopReference> m_owner;
    Atomic<int> m_status { -1 };
};
}
