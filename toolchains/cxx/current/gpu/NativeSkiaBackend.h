/* SPDX-License-Identifier: MIT */
#pragma once
#include <AK/Optional.h>
#include <pthread.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/PaintingSurface.h>
#include "skia_native_context.h"
#include "nvk_native_scene_image.h"
#include "skia_native_allocator.h"
#include <gpu/ganesh/GrDirectContext.h>
#include <LibCore/Timer.h>

// Same-device backend for the native renderer. Its Vulkan device must outlive
// every PaintingSurface/publication. Queue submission is owned by the GPU task.
class NativeSkiaBackend final : public Gfx::SkiaBackendContext {
public:
    static RefPtr<NativeSkiaBackend> create(aluminos_skia_context const&);
    ~NativeSkiaBackend() override;
    GrDirectContext* sk_context() const override;
    // All Ganesh access and publication retirement belong to this task.
    void assert_owner() const;
    // Raster and scene submissions share this owner. Age-based cache trimming
    // runs only after both have been idle; Skia's allocation budget stays active.
    void note_render_activity();
    Gfx::MetalContext& metal_context() override;
    Gfx::VulkanContext const& vulkan_context() override;
    void const* native_video_device() const override { return m_video_device; }
    // Producer excludes writes until release. The returned owner belongs to the
    // caller until native scene import succeeds; errors must release it here.
    Optional<aluminos_nvk_published_image> publish(NonnullRefPtr<Gfx::PaintingSurface>);
    size_t publication_count();
    sk_sp<AluminOSSkiaAllocator> allocator_for_diagnostics() const { return m_allocator; }
private:
    void perform_post_flush_cleanup() override;
    RefPtr<Core::Timer> m_idle_cleanup;
    struct Publication;
    pthread_t m_owner;
    size_t m_publications { 0 };
    NativeSkiaBackend(sk_sp<AluminOSSkiaAllocator>,sk_sp<GrDirectContext>,VkDevice);
    VkDevice m_video_device;
    sk_sp<AluminOSSkiaAllocator> m_allocator;
    sk_sp<GrDirectContext> m_context;
};
