/* SPDX-License-Identifier: MIT */
#pragma once
#include <AK/Optional.h>
#include <LibGfx/SkiaBackendContext.h>
#include <LibGfx/PaintingSurface.h>
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "skia_native_allocator.h"
#include <gpu/ganesh/GrDirectContext.h>

// Same-device backend for the native renderer. Its Vulkan device must outlive
// every PaintingSurface/publication. Queue submission is owned by the GPU task.
class NativeSkiaBackend final : public Gfx::SkiaBackendContext {
public:
    static RefPtr<NativeSkiaBackend> create(aluminos_skia_context const&);
    ~NativeSkiaBackend() override;
    GrDirectContext* sk_context() const override;
    void flush_and_submit(SkSurface*) override;
    Gfx::MetalContext& metal_context() override;
    Gfx::VulkanContext const& vulkan_context() override;
    // Producer excludes writes until release. The returned owner belongs to the
    // caller until native scene import succeeds; errors must release it here.
    Optional<aluminos_nvk_published_image> publish(NonnullRefPtr<Gfx::PaintingSurface>);
    size_t publication_count();
    sk_sp<AluminOSSkiaAllocator> allocator_for_diagnostics() const { return m_allocator; }
private:
    struct Publication;
    size_t m_publications { 0 };
    NativeSkiaBackend(sk_sp<AluminOSSkiaAllocator>,sk_sp<GrDirectContext>);
    sk_sp<AluminOSSkiaAllocator> m_allocator;
    sk_sp<GrDirectContext> m_context;
};
