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
        backend->lock();
        VERIFY(backend->m_publications > 0);
        --backend->m_publications;
        backend->unlock();
    }
    static void complete(void* opaque)
    {
        std::unique_ptr<std::shared_ptr<bool>> state(static_cast<std::shared_ptr<bool>*>(opaque));
        **state = true;
    }
    static VkResult poll(void* opaque)
    {
        auto& image = *static_cast<Publication*>(opaque);
        image.backend->lock();
        ScopeGuard unlock = [&] { image.backend->unlock(); };
        auto* context = image.backend->sk_context();
        context->checkAsyncWorkCompletion();
        if (context->abandoned())
            return VK_ERROR_DEVICE_LOST;
        return *image.finished ? VK_SUCCESS : VK_NOT_READY;
    }
    static void release(void* opaque)
    {
        // PaintingSurface's destructor takes its own context lock. Never invoke
        // this under a scene/UI lock or while holding the backend lock.
        delete static_cast<Publication*>(opaque);
    }
};

NativeSkiaBackend::NativeSkiaBackend(sk_sp<AluminOSSkiaAllocator> allocator, sk_sp<GrDirectContext> context)
    : m_allocator(std::move(allocator))
    , m_context(std::move(context))
{
}
NativeSkiaBackend::~NativeSkiaBackend()
{
    // The last publication/surface releases this backend during scene teardown,
    // while its borrowed VkDevice is still alive. Check in release builds too.
    VERIFY(m_publications == 0);
    VERIFY(m_context->unique());
    m_context.reset();
    auto [allocated, used] = m_allocator->totalAllocatedAndUsedMemory();
    VERIFY(allocated == 0 && used == 0);
    fprintf(stderr, "AluminOS: SKIA released publications=0 allocator-live=0 context=destroyed\n");
}
GrDirectContext* NativeSkiaBackend::sk_context() const { return m_context.get(); }
Gfx::MetalContext& NativeSkiaBackend::metal_context() { VERIFY_NOT_REACHED(); }
Gfx::VulkanContext const& NativeSkiaBackend::vulkan_context() { VERIFY_NOT_REACHED(); }

RefPtr<NativeSkiaBackend> NativeSkiaBackend::create(aluminos_skia_context const& native)
{
    if (!native.instance_proc || !native.device_proc)
        return nullptr;
    auto properties = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(native.instance_proc(native.instance, "vkGetPhysicalDeviceMemoryProperties"));
    if (!properties)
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
    backend.fMaxAPIVersion = VK_API_VERSION_1_1;
    backend.fMemoryAllocator = allocator;
    backend.fGetProc = [native](char const* name, VkInstance instance, VkDevice device) {
        return device ? native.device_proc(device, name) : native.instance_proc(instance, name);
    };
    auto context = GrDirectContexts::MakeVulkan(backend);
    if (!context)
        return nullptr;
    return adopt_ref(*new NativeSkiaBackend(std::move(allocator), std::move(context)));
}

void NativeSkiaBackend::flush_and_submit(SkSurface* surface)
{
    // DisplayListPlayer's flush is a recording boundary. The publication below
    // submits once, after the final layout transition and completion callback.
    m_context->flush(surface);
}

Optional<aluminos_nvk_published_image> NativeSkiaBackend::publish(NonnullRefPtr<Gfx::PaintingSurface> surface)
{
    if (surface->sk_surface().recordingContext() != m_context.get())
        return {};
    // Keep this before the lock guard: failure destroys PaintingSurface only
    // after unlocking, because its destructor locks the same context.
    auto publication = std::unique_ptr<Publication>(new Publication { *this, surface, std::make_shared<bool>(false) });
    lock();
    ScopeGuard unlock = [&] { this->unlock(); };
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
    lock();
    auto count = m_publications;
    unlock();
    return count;
}
