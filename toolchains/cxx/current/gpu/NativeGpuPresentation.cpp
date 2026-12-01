// SPDX-License-Identifier: MIT
#include "NativeGpuPresentation.h"
#include <AK/RefCounted.h>
#include <AK/Atomic.h>

namespace AluminOS {
struct NativeGpuPresentation::LeaseState final : RefCounted<LeaseState> {
    LeaseState(NonnullRefPtr<NativeSkiaBackend> value, NativeGpuPresentation& owner)
        : backend(move(value)), presentation(&owner) { }
    ~LeaseState() { backend->assert_owner(); VERIFY(in_flight.is_empty()); }
    void released(Web::CompositorContextId context, i32 bitmap)
    {
        backend->assert_owner();
        auto it = in_flight.find(context);
        VERIFY(it != in_flight.end() && it->value.remove(bitmap));
        if (it->value.is_empty()) in_flight.remove(it);
        if (presentation) presentation->release_buffer(context, bitmap);
    }
    NonnullRefPtr<NativeSkiaBackend> backend;
    NativeGpuPresentation* presentation; // GPU-owner-only; detached at shutdown.
    HashMap<Web::CompositorContextId, HashTable<i32>> in_flight;
};
struct NativeGpuPresentation::Lease {
    NonnullRefPtr<LeaseState> state;
    Web::CompositorContextId context;
    i32 bitmap;
    aluminos_nvk_published_image producer;
    static VkResult poll(void* pointer)
    {
        auto& lease = *static_cast<Lease*>(pointer);
        lease.state->backend->assert_owner();
        return lease.producer.poll_ready(lease.producer.owner);
    }
    static void release(void* pointer)
    {
        auto* lease = static_cast<Lease*>(pointer);
        auto state = lease->state;
        state->backend->assert_owner();
        auto context = lease->context;
        auto bitmap = lease->bitmap;
        // Retire the producer reference before allowing another paint.
        lease->producer.release(lease->producer.owner);
        delete lease;
        state->released(context, bitmap);
    }
};
NativeGpuPresentation::NativeGpuPresentation(NonnullRefPtr<NativeSkiaBackend> backend, Function<bool(Frame const&)> admit, Function<void(Web::CompositorContextId)> unbind, Function<void()> stop)
    : m_backend(move(backend)), m_admit(move(admit)), m_unbind(move(unbind)), m_stop(move(stop)), m_leases(adopt_ref(*new LeaseState(m_backend, *this)))
{
    m_backend->assert_owner();
    VERIFY(m_admit && m_unbind && m_stop);
}
NativeGpuPresentation::~NativeGpuPresentation()
{
    m_backend->assert_owner();
    VERIFY(m_stopped && !m_leases->presentation);
}
void NativeGpuPresentation::allocate(Web::CompositorContextId context, Vector<i32> ids, Vector<NonnullRefPtr<Gfx::PaintingSurface>>&& surfaces)
{
    m_backend->assert_owner();
    VERIFY(!m_stopped && ids.size() == surfaces.size());
    if (!m_surfaces.contains(context)) m_surfaces.set(context, {});
    auto& buffers = m_surfaces.find(context)->value;
    // Reallocation replaces the catalog; consumer leases retain old images.
    buffers.clear();
    m_previous.remove(context);
    for (size_t i = 0; i < ids.size(); ++i) {
        VERIFY(surfaces[i]->skia_backend_context() == m_backend.ptr());
        VERIFY(!buffers.contains(ids[i]));
        buffers.set(ids[i], move(surfaces[i]));
    }
}
void NativeGpuPresentation::retire(Web::CompositorContextId context, Vector<i32> ids)
{
    m_backend->assert_owner();
    auto it = m_surfaces.find(context);
    if (it == m_surfaces.end()) return;
    for (auto id : ids) it->value.remove(id);
    if (it->value.is_empty()) m_surfaces.remove(it);
}
void NativeGpuPresentation::unbind(Web::CompositorContextId context)
{
    m_backend->assert_owner();
    VERIFY(!m_stopped);
    m_surfaces.remove(context);
    m_previous.remove(context);
    m_unbind(context);
}
void NativeGpuPresentation::present(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 bitmap, double scale)
{
    present_with_capture(context, content, damage, bitmap, scale, {});
}
void NativeGpuPresentation::present_with_capture(Web::CompositorContextId context, Gfx::IntRect content, Gfx::IntRect damage, i32 bitmap, double scale, RefPtr<NativeFrameCapture> capture)
{
    m_backend->assert_owner();
    VERIFY(!m_stopped);
    auto buffers = m_surfaces.find(context);
    VERIFY(buffers != m_surfaces.end());
    auto surface = buffers->value.get(bitmap);
    VERIFY(surface.has_value());
    if (!m_leases->in_flight.contains(context)) m_leases->in_flight.set(context, {});
    auto& held = m_leases->in_flight.find(context)->value;
    VERIFY(!held.contains(bitmap));
    auto image = m_backend->publish(**surface);
    VERIFY(image.has_value());
    held.set(bitmap);
    auto* lease = new Lease { m_leases, context, bitmap, *image };
    image->owner = lease;
    image->poll_ready = Lease::poll;
    image->release = Lease::release;
    static Atomic<u64> next_publication { 1 };
    auto publication = next_publication.fetch_add(1);
    VERIFY(publication);
    auto previous = m_previous.get(context).value_or(0);
    // Advance even when admission drops a frame: a later reader must repaint
    // the whole body if its pixels predate the producer's damage history.
    m_previous.set(context, publication);
    if (!m_admit({context, content, damage, bitmap, scale, *image, move(capture), (*surface)->native_video_samples(), previous, publication}))
        image->release(image->owner);
}
void NativeGpuPresentation::shutdown()
{
    m_backend->assert_owner();
    if (m_stopped) return;
    m_stopped = true;
    m_stop();
    m_leases->presentation = nullptr;
    set_release_callback({});
    m_surfaces.clear();
    m_admit = nullptr;
    m_unbind = nullptr;
    m_stop = nullptr;
}
}
