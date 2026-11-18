/* SPDX-License-Identifier: MIT */
#include "NativeSkiaBackend.h"
#include <AK/ScopeGuard.h>
#include <core/SkSurface.h>
#include <gpu/ganesh/GrBackendSurface.h>
#include <gpu/ganesh/SkSurfaceGanesh.h>
#include <gpu/ganesh/vk/GrVkBackendSurface.h>
#include <gpu/ganesh/vk/GrVkDirectContext.h>
#include <gpu/ganesh/vk/GrVkTypes.h>
#include <gpu/vk/VulkanBackendContext.h>
#include <gpu/vk/VulkanMutableTextureState.h>
#include <memory>
#include <stdio.h>

struct NativeSkiaBackend::Publication {
    NonnullRefPtr<NativeSkiaBackend> backend;
    NonnullRefPtr<Gfx::PaintingSurface> surface;
    std::shared_ptr<bool> finished;
    ~Publication()
    {
        backend->assert_owner();
        VERIFY(backend->m_publications > 0);
        --backend->m_publications;
    }
    static void complete(void* opaque)
    {
        std::unique_ptr<std::shared_ptr<bool>> state(static_cast<std::shared_ptr<bool>*>(opaque));
        **state = true;
    }
    static VkResult poll(void* opaque)
    {
        auto& image = *static_cast<Publication*>(opaque);
        image.backend->assert_owner();
        auto* context = image.backend->sk_context();
        context->checkAsyncWorkCompletion();
        if (context->abandoned())
            return VK_ERROR_DEVICE_LOST;
        return *image.finished ? VK_SUCCESS : VK_NOT_READY;
    }
    static void release(void* opaque)
    {
        // Surface destruction and GPU resource retirement execute on the owner.
        // Never invoke this under a scene/UI lock.
        delete static_cast<Publication*>(opaque);
    }
};

NativeSkiaBackend::NativeSkiaBackend(sk_sp<AluminOSSkiaAllocator> allocator, sk_sp<GrDirectContext> context, VkDevice video_device)
    : m_owner(pthread_self())
    , m_video_device(video_device)
    , m_allocator(std::move(allocator))
    , m_context(std::move(context))
{
}
NativeSkiaBackend::~NativeSkiaBackend()
{
    // The last publication/surface releases this backend during scene teardown,
    // while its borrowed VkDevice is still alive. Check in release builds too.
    assert_owner();
    if (m_idle_cleanup) {
        m_idle_cleanup->stop();
        m_idle_cleanup = nullptr;
    }
    VERIFY(m_publications == 0);
    VERIFY(m_context->unique());
    m_context.reset();
    auto [allocated, used] = m_allocator->totalAllocatedAndUsedMemory();
    VERIFY(allocated == 0 && used == 0);
    fprintf(stderr, "AluminOS: SKIA released publications=0 allocator-live=0 context=destroyed\n");
}
void NativeSkiaBackend::assert_owner() const { VERIFY(pthread_equal(m_owner, pthread_self())); }
void NativeSkiaBackend::perform_post_flush_cleanup()
{
    note_render_activity();
}
void NativeSkiaBackend::note_render_activity()
{
    assert_owner();
    // Destruction of aged Vulkan resources can take several frame periods.
    // Keep the bounded cache during rendering and trim on the same GPU owner
    // after quiescence, never from another thread or inside a frame submission.
    if (!m_idle_cleanup) {
        // Match the upstream resource age so the one idle pass can reclaim
        // resources from the last frame without a repeating idle wakeup.
        m_idle_cleanup = Core::Timer::create_single_shot(AK::Duration::from_seconds(5), [this] {
            assert_owner();
            Gfx::SkiaBackendContext::perform_post_flush_cleanup();
        });
    }
    m_idle_cleanup->restart();
}
GrDirectContext* NativeSkiaBackend::sk_context() const { assert_owner(); return m_context.get(); }
Gfx::MetalContext& NativeSkiaBackend::metal_context() { VERIFY_NOT_REACHED(); }
Gfx::VulkanContext const& NativeSkiaBackend::vulkan_context() { VERIFY_NOT_REACHED(); }

RefPtr<NativeSkiaBackend> NativeSkiaBackend::create(aluminos_skia_context const& native)
{
    if (!native.instance_proc || !native.device_proc)
        return nullptr;
    auto properties = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(native.instance_proc(native.instance, "vkGetPhysicalDeviceMemoryProperties"));
    auto device_properties = reinterpret_cast<PFN_vkGetPhysicalDeviceProperties>(native.instance_proc(native.instance, "vkGetPhysicalDeviceProperties"));
    if (!properties || !device_properties)
        return nullptr;
    VkPhysicalDeviceMemoryProperties heaps {};
    properties(native.physical, &heaps);
    auto allocator = sk_make_sp<AluminOSSkiaAllocator>(native.device, heaps, native.device_proc);
    skgpu::VulkanBackendContext backend;
    backend.fInstance = native.instance;
    backend.fPhysicalDevice = native.physical;
    backend.fDevice = native.device;
    backend.fQueue = native.queue;
    backend.fGraphicsQueueIndex = 0;
    VkPhysicalDeviceProperties physical {};
    device_properties(native.physical, &physical);
    backend.fMaxAPIVersion = physical.apiVersion < VK_API_VERSION_1_1 ? physical.apiVersion : VK_API_VERSION_1_1;
    VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES };
    ycbcr.samplerYcbcrConversion = native.sampler_ycbcr;
    VkPhysicalDeviceFeatures2 features { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2 };
    features.pNext = native.sampler_ycbcr ? &ycbcr : nullptr;
    backend.fDeviceFeatures2 = &features;
    backend.fMemoryAllocator = allocator;
    backend.fGetProc = [native](char const* name, VkInstance instance, VkDevice device) {
        return device ? native.device_proc(device, name) : native.instance_proc(instance, name);
    };
    auto context = GrDirectContexts::MakeVulkan(backend);
    if (!context)
        return nullptr;
    context->setResourceCacheLimit(256 * 1024 * 1024);
    return adopt_ref(*new NativeSkiaBackend(std::move(allocator), std::move(context), native.sampler_ycbcr ? native.device : VK_NULL_HANDLE));
}

Optional<aluminos_nvk_published_image> NativeSkiaBackend::publish(NonnullRefPtr<Gfx::PaintingSurface> surface)
{
    assert_owner();
    if (surface->sk_surface().recordingContext() != m_context.get())
        return {};
    // Publication owns the image until the scene retires its last use.
    auto publication = std::unique_ptr<Publication>(new Publication { *this, surface, std::make_shared<bool>(false) });
    ++m_publications;
    auto texture = SkSurfaces::GetBackendTexture(&surface->sk_surface(), SkSurfaces::BackendHandleAccess::kFlushRead);
    GrVkImageInfo image {};
    if (!GrBackendTextures::GetVkImageInfo(texture, &image) || image.fSampleCount != 1 || !(image.fImageUsageFlags & VK_IMAGE_USAGE_SAMPLED_BIT))
        return {};
    auto state = skgpu::MutableTextureStates::MakeVulkan(VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, 0);
    GrFlushInfo flush {};
    flush.fFinishedProc = Publication::complete;
    flush.fFinishedContext = new std::shared_ptr<bool>(publication->finished);
    m_context->flush(&surface->sk_surface(), flush, &state);
    if (!m_context->submit(GrSyncCpu::kNo))
        return {};
    auto size = surface->size();
    return aluminos_nvk_published_image { image.fImage, image.fFormat,
        static_cast<uint32_t>(size.width()), static_cast<uint32_t>(size.height()),
        publication.release(), Publication::poll, Publication::release };
}

size_t NativeSkiaBackend::publication_count()
{
    assert_owner();
    return m_publications;
}
