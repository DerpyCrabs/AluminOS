// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Function.h>
#include <LibGfx/Rect.h>
#include <AluminOSNativeRuntime/NativeFrameCapture.h>
#include <AK/ThreadID.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Vector.h>
#include <Compositor/PaintingSurface.h>
#include <LibWebCommon/Page/CompositorContextId.h>

namespace AluminOS {
// All calls, including release_buffer(), run on the compositor/GPU owner.
// The presentation retains each published surface until its consumers finish;
// releasing a buffer permits the compositor to render into it again.
class NativePresentation {
public:
    AK_ALLOC_WITH_KMALLOC;
    virtual ~NativePresentation() = default;
    virtual void allocate(Web::CompositorContextId, Vector<i32>, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&&) = 0;
    virtual void retire(Web::CompositorContextId, Vector<i32>) = 0;
    // No further frames arrive until a new allocation/binding. Consumers may
    // retire existing reads asynchronously; their leases remain valid.
    virtual void unbind(Web::CompositorContextId) = 0;
    virtual void present(Web::CompositorContextId, Gfx::IntRect content, Gfx::IntRect damage, i32 bitmap_id, double scale) = 0;
    // Terminal teardown only: detach consumers and callbacks before returning.
    // An implementation may retain independent leases for outstanding GPU reads;
    // those leases must not call this presentation after shutdown. The device
    // owner drains outstanding work before destroying the GPU device.
    virtual void shutdown() = 0;
    virtual void present_with_capture(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 bitmap, double scale, RefPtr<NativeFrameCapture>) { present(context, content, damage, bitmap, scale); }

    void release_buffer(Web::CompositorContextId context, i32 bitmap_id)
    {
        VERIFY(m_owner.is_current_thread());
        if (m_release) m_release(context, bitmap_id);
    }
    void set_release_callback(Function<void(Web::CompositorContextId, i32)> callback) { VERIFY(m_owner.is_current_thread()); m_release = move(callback); }
private:
    AK::ThreadID m_owner { AK::ThreadID::current() };
    Function<void(Web::CompositorContextId, i32)> m_release;
};
using NativePresentationFactory = Function<NonnullOwnPtr<NativePresentation>(u64 presentation_id)>;
}
