// SPDX-License-Identifier: MIT
#pragma once
#include "NativeSkiaBackend.h"
#include <Compositor/NativePresentation.h>
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <LibGfx/Rect.h>

namespace AluminOS {
// All methods and consumer callbacks run on the same GPU owner. Admission takes
// the image reference only on true. A consumer retains it through its last GPU
// read, then calls release exactly once. stop() removes the consumer bindings;
// outstanding reads may retire afterward. Their leases retain the backend and
// suppress notifications to the closed presentation. The device owner drains
// those leases before destroying its Vulkan device.
// unbind(context) removes that context from the consumer's scene; already
// submitted reads may finish later. A rebind cannot revoke their leases.
class NativeGpuPresentation final : public NativePresentation {
public:
    struct Frame {
        Web::CompositorContextId context;
        Gfx::IntRect content, damage;
        i32 bitmap;
        double scale;
        aluminos_nvk_published_image image;
        RefPtr<NativeFrameCapture> capture;
        Vector<Gfx::PaintingSurface::NativeVideoSample> video_samples;
        u64 previous_publication { 0 }, publication { 0 };
    };
    NativeGpuPresentation(NonnullRefPtr<NativeSkiaBackend>, Function<bool(Frame const&)> admit, Function<void(Web::CompositorContextId)> unbind, Function<void()> stop);
    ~NativeGpuPresentation() override;
    void allocate(Web::CompositorContextId, Vector<i32>, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&&) override;
    void retire(Web::CompositorContextId, Vector<i32>) override;
    void unbind(Web::CompositorContextId) override;
    void present(Web::CompositorContextId, Gfx::IntRect, Gfx::IntRect, i32, double) override;
    void shutdown() override;
    void present_with_capture(Web::CompositorContextId, Gfx::IntRect, Gfx::IntRect, i32, double, RefPtr<NativeFrameCapture>) override;
private:
    struct Lease;
    struct LeaseState;
    NonnullRefPtr<NativeSkiaBackend> m_backend;
    Function<bool(Frame const&)> m_admit;
    Function<void(Web::CompositorContextId)> m_unbind;
    Function<void()> m_stop;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
    NonnullRefPtr<LeaseState> m_leases;
    HashMap<Web::CompositorContextId, u64> m_previous;
    bool m_stopped { false };
};
}
