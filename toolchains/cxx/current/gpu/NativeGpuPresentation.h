// SPDX-License-Identifier: MIT
#pragma once
#include "NativeSkiaBackend.h"
#include "../services/NativePresentation.h"
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <LibGfx/Rect.h>

namespace AluminOS {
// All methods and consumer callbacks run on the same GPU owner. Admission takes
// the image reference only on true. A consumer retains it through its last GPU
// read, then calls release exactly once. stop() retires every accepted image
// before returning; only terminal shutdown may wait for GPU work.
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
    void released(Web::CompositorContextId, i32);
    NonnullRefPtr<NativeSkiaBackend> m_backend;
    Function<bool(Frame const&)> m_admit;
    Function<void(Web::CompositorContextId)> m_unbind;
    Function<void()> m_stop;
    HashMap<Web::CompositorContextId, HashMap<i32, NonnullRefPtr<Gfx::PaintingSurface>>> m_surfaces;
    HashMap<Web::CompositorContextId, HashTable<i32>> m_in_flight;
    bool m_stopped { false };
};
}
