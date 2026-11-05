// SPDX-License-Identifier: MIT
#pragma once
#include "NativeGpuPresentation.h"
#include <AK/OwnPtr.h>
#include <AK/ThreadID.h>

namespace AluminOS {
// GPU-owner-local bridge to a consumer that temporarily cannot accept images.
// Admission owns the image only on true. Keep the latest frame per producer/view
// in its original queue position, so a busy page cannot starve other windows.
// Dispatch transfers ownership only on true; false retains the exact frame.
// The dispatch callback must not reenter this queue. Image-release callbacks
// may reenter lifecycle methods. No method waits for GPU completion.
class NativeGpuFrameQueue {
public:
    using Frame = NativeGpuPresentation::Frame;
    explicit NativeGpuFrameQueue(size_t capacity = 64);
    ~NativeGpuFrameQueue();
    bool admit(u64 producer, Frame const&);
    bool dispatch(Function<bool(Frame const&)> const&);
    void unbind(u64 producer, Web::CompositorContextId);
    void remove_producer(u64 producer);
    void shutdown();
    size_t size() const;
private:
    struct Entry;
    void check() const;
    AK::ThreadID m_owner { AK::ThreadID::current() };
    Vector<OwnPtr<Entry>> m_entries;
    size_t m_capacity;
    bool m_closed { false }, m_dispatching { false };
};
}
