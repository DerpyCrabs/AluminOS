// SPDX-License-Identifier: MIT
#include "NativeGpuFrameQueue.h"
#include <AK/ScopeGuard.h>

namespace AluminOS {
struct NativeGpuFrameQueue::Entry {
    AK_ALLOC_WITH_KMALLOC;
    Entry(u64 producer, Frame const& frame) : producer(producer), frame(frame) { }
    ~Entry() { if (owns_image) frame.image.release(frame.image.owner); }
    u64 producer;
    Frame frame;
    bool owns_image { true };
};
NativeGpuFrameQueue::NativeGpuFrameQueue(size_t capacity) : m_capacity(capacity)
{
    VERIFY(capacity && capacity <= 64);
}
NativeGpuFrameQueue::~NativeGpuFrameQueue() { shutdown(); }
void NativeGpuFrameQueue::check() const { VERIFY(m_owner.is_current_thread() && !m_dispatching); }
size_t NativeGpuFrameQueue::size() const { check(); return m_entries.size(); }
bool NativeGpuFrameQueue::admit(u64 producer, Frame const& frame)
{
    check();
    if (m_closed || !producer || !frame.capture || !frame.image.owner || !frame.image.poll_ready || !frame.image.release)
        return false;
    for (auto& entry : m_entries) {
        if (entry->producer != producer || entry->frame.capture->view != frame.capture->view) continue;
        // Install the new frame before releasing the old consumer lease. Buffer
        // availability callbacks observe the latest admitted state.
        auto displaced = exchange(entry, make<Entry>(producer, frame));
        displaced = nullptr;
        return true;
    }
    if (m_entries.size() == m_capacity) return false;
    m_entries.append(make<Entry>(producer, frame));
    return true;
}
bool NativeGpuFrameQueue::dispatch(Function<bool(Frame const&)> const& submit)
{
    check();
    if (m_closed || m_entries.is_empty()) return false;
    VERIFY(submit);
    m_dispatching = true;
    ScopeGuard restore = [&] { m_dispatching = false; };
    auto& entry = *m_entries[0];
    if (!submit(entry.frame)) return false;
    entry.owns_image = false;
    m_entries.remove(0);
    return true;
}
void NativeGpuFrameQueue::unbind(u64 producer, Web::CompositorContextId context)
{
    check();
    Vector<OwnPtr<Entry>> retired;
    for (size_t i = m_entries.size(); i > 0; --i)
        if (m_entries[i - 1]->producer == producer && m_entries[i - 1]->frame.context == context)
            retired.append(m_entries.take(i - 1));
    // Releasing an image may notify the compositor and reenter lifecycle code.
    // Finish all vector mutations before invoking those callbacks.
    retired.clear();
}
void NativeGpuFrameQueue::remove_producer(u64 producer)
{
    check();
    Vector<OwnPtr<Entry>> retired;
    for (size_t i = m_entries.size(); i > 0; --i)
        if (m_entries[i - 1]->producer == producer) retired.append(m_entries.take(i - 1));
    retired.clear();
}
void NativeGpuFrameQueue::shutdown()
{
    check();
    if (exchange(m_closed, true)) return;
    auto retired = move(m_entries);
    retired.clear();
}
}
