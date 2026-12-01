// SPDX-License-Identifier: MIT
#include "NativeVideoFramePool.h"
#include <AluminOSNativeRuntime/NativeVulkanVideoImage.h>
#include <AK/Atomic.h>
#include <AK/ScopeGuard.h>
#include <errno.h>
extern "C" {
#include <libavutil/frame.h>
#include <libavutil/hwcontext_vulkan.h>
}
namespace AluminOS {
namespace {
Atomic<u64> next_id { 1 };
Atomic<size_t> pool_count { 0 };
Atomic<u64> snapshot_bytes { 0 };
template<typename T> T device_proc(aluminos_skia_context const& native, char const* name)
{
    auto function = reinterpret_cast<T>(native.device_proc(native.device, name));
    VERIFY(function);
    return function;
}
#define VK(name) device_proc<PFN_vk##name>(m_native, "vk" #name)
class Lease final : public NativeVideoSurface {
public:
    Lease(NonnullRefPtr<NativeVideoFramePool> pool, size_t slot, Gfx::IntSize size,
        NativeVulkanVideoImage image, NonnullRefPtr<Core::WeakEventLoopReference> loop, pthread_t owner)
        : NativeVideoSurface(next_id.fetch_add(1), size), m_pool(move(pool)), m_slot(slot), m_image(image), m_loop(move(loop)), m_owner(owner) { }
    ~Lease() override
    {
        if (pthread_equal(pthread_self(), m_owner)) {
            m_pool->release(m_slot);
        } else {
            auto loop = m_loop->take();
            // Device owner outlives every native surface, including IPC leases.
            VERIFY(loop);
            loop->deferred_invoke([pool = m_pool, slot = m_slot] { pool->release(slot); });
        }
    }
    NativeVulkanVideoImage const* vulkan_image() const override { return &m_image; }
private:
    NonnullRefPtr<NativeVideoFramePool> m_pool;
    size_t m_slot;
    NativeVulkanVideoImage m_image;
    NonnullRefPtr<Core::WeakEventLoopReference> m_loop;
    pthread_t m_owner;
};
}
struct NativeVideoFramePool::Slot {
    AK_ALLOC_WITH_KMALLOC;
    aluminos_skia_context m_native;
    Gfx::IntSize size;
    NativeVulkanVideoImage image {};
    VkCommandPool pool { VK_NULL_HANDLE };
    VkCommandBuffer command { VK_NULL_HANDLE };
    VkFence fence { VK_NULL_HANDLE };
    AVFrame* source { nullptr };
    bool held { false }, initialized { false };
    Slot(aluminos_skia_context const& native, Gfx::IntSize extent) : m_native(native), size(extent) { }
    ~Slot()
    {
        // The pool retires submitted copies before releasing its slots.
        VERIFY(!source);
        if (fence) VK(DestroyFence)(m_native.device, fence, nullptr);
        if (command) VK(FreeCommandBuffers)(m_native.device, pool, 1, &command);
        if (image.image) VK(DestroyImage)(m_native.device, image.image, nullptr);
        if (image.memory) {
            VK(FreeMemory)(m_native.device, image.memory, nullptr);
            snapshot_bytes.fetch_sub(image.allocation_size);
        }
    }
};
NativeVideoFramePool::NativeVideoFramePool(aluminos_skia_context const& native, NonnullRefPtr<Core::WeakEventLoopReference> loop)
    : m_native(native), m_loop(move(loop)), m_owner(pthread_self()) { pool_count.fetch_add(1); }
u64 NativeVideoFramePool::live_snapshot_bytes() { return snapshot_bytes.load(); }
size_t NativeVideoFramePool::live_pools() { return pool_count.load(); }
void NativeVideoFramePool::assert_owner() const { VERIFY(pthread_equal(pthread_self(), m_owner)); }
void NativeVideoFramePool::retire_copy(Slot& slot)
{
    if (!slot.source) return;
    VERIFY(VK(WaitForFences)(m_native.device, 1, &slot.fence, VK_TRUE, 2000000000ull) == VK_SUCCESS);
    av_frame_free(&slot.source);
}
NativeVideoFramePool::~NativeVideoFramePool()
{
    assert_owner();
    for (auto& slot : m_slots) { VERIFY(!slot->held); retire_copy(*slot); }
    m_slots.clear();
    if (m_commands) VK(DestroyCommandPool)(m_native.device, m_commands, nullptr);
    pool_count.fetch_sub(1);
}
ErrorOr<NonnullOwnPtr<NativeVideoFramePool::Slot>> NativeVideoFramePool::create_slot(Gfx::IntSize size)
{
    if (!m_commands) {
        VkCommandPoolCreateInfo info { VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO };
        info.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
        info.queueFamilyIndex = 0;
        if (VK(CreateCommandPool)(m_native.device, &info, nullptr, &m_commands) != VK_SUCCESS) return Error::from_errno(ENOMEM);
    }
    auto slot = make<Slot>(m_native, size);
    auto& image = slot->image;
    image.device = m_native.device;
    image.format = VK_FORMAT_G8_B8R8_2PLANE_420_UNORM;
    image.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    auto properties = reinterpret_cast<PFN_vkGetPhysicalDeviceFormatProperties>(m_native.instance_proc(m_native.instance, "vkGetPhysicalDeviceFormatProperties"));
    VkFormatProperties format {};
    properties(m_native.physical, image.format, &format);
    image.format_features = format.optimalTilingFeatures;
    uint32_t families[] { 0, m_native.video_queue_family };
    VkImageCreateInfo info { VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO };
    info.imageType = VK_IMAGE_TYPE_2D; info.format = image.format;
    info.extent = { static_cast<u32>(size.width()), static_cast<u32>(size.height()), 1 };
    info.mipLevels = 1; info.arrayLayers = 1; info.samples = VK_SAMPLE_COUNT_1_BIT;
    info.tiling = VK_IMAGE_TILING_OPTIMAL; info.usage = image.usage;
    info.sharingMode = VK_SHARING_MODE_CONCURRENT; info.queueFamilyIndexCount = 2; info.pQueueFamilyIndices = families;
    if (VK(CreateImage)(m_native.device, &info, nullptr, &image.image) != VK_SUCCESS) return Error::from_errno(ENOMEM);
    VkMemoryRequirements requirements;
    VK(GetImageMemoryRequirements)(m_native.device, image.image, &requirements);
    auto heaps = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(m_native.instance_proc(m_native.instance, "vkGetPhysicalDeviceMemoryProperties"));
    VkPhysicalDeviceMemoryProperties memory;
    heaps(m_native.physical, &memory);
    uint32_t type = UINT32_MAX;
    for (uint32_t i = 0; i < memory.memoryTypeCount; ++i)
        if ((requirements.memoryTypeBits & (1u << i)) && (memory.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) { type = i; break; }
    if (type == UINT32_MAX) return Error::from_errno(ENOTSUP);
    VkMemoryAllocateInfo allocation { VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO };
    allocation.allocationSize = requirements.size; allocation.memoryTypeIndex = type;
    if (VK(AllocateMemory)(m_native.device, &allocation, nullptr, &image.memory) != VK_SUCCESS) return Error::from_errno(ENOMEM);
    image.allocation_size = requirements.size;
    snapshot_bytes.fetch_add(image.allocation_size);
    if (VK(BindImageMemory)(m_native.device, image.image, image.memory, 0) != VK_SUCCESS) return Error::from_errno(EIO);
    slot->pool = m_commands;
    VkCommandBufferAllocateInfo command { VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO };
    command.commandPool = m_commands; command.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY; command.commandBufferCount = 1;
    if (VK(AllocateCommandBuffers)(m_native.device, &command, &slot->command) != VK_SUCCESS) return Error::from_errno(ENOMEM);
    VkFenceCreateInfo fence { VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
    if (VK(CreateFence)(m_native.device, &fence, nullptr, &slot->fence) != VK_SUCCESS) return Error::from_errno(ENOMEM);
    return slot;
}
void NativeVideoFramePool::release(size_t index)
{
    assert_owner();
    auto& slot = *m_slots[index];
    VERIFY(slot.held);
    slot.held = false;
    // No CPU wait in normal retirement. Keep the source reference until the
    // copy fence is ready; the next acquire or pool teardown retires it.
    if (slot.source && VK(GetFenceStatus)(m_native.device, slot.fence) == VK_SUCCESS)
        av_frame_free(&slot.source);
    if (m_available) {
        // A frame discarded before its copy completes must not signal a free
        // slot prematurely: the decoder would retry once and then sleep forever.
        // Presented frames have already completed this copy on the same queue.
        retire_copy(slot);
        m_available();
    }
}
ErrorOr<NonnullRefPtr<NativeVideoSurface>> NativeVideoFramePool::snapshot(AVFrame*& frame)
{
    assert_owner();
    if (!frame || frame->format != AV_PIX_FMT_VULKAN || !frame->hw_frames_ctx || frame->width <= 0 || frame->height <= 0)
        return Error::from_errno(EINVAL);
    auto& frames = *reinterpret_cast<AVHWFramesContext*>(frame->hw_frames_ctx->data);
    auto& layout = *static_cast<AVVulkanFramesContext*>(frames.hwctx);
    auto& source = *reinterpret_cast<AVVkFrame*>(frame->data[0]);
    if (layout.format[0] != VK_FORMAT_G8_B8R8_2PLANE_420_UNORM || source.img[1] || source.queue_family[0] != VK_QUEUE_FAMILY_IGNORED || source.sem_value[0] == UINT64_MAX)
        return Error::from_errno(ENOTSUP);
    Gfx::IntSize extent { frame->width, frame->height };
    size_t index = 0;
    for (; index < m_slots.size(); ++index) {
        auto& slot = *m_slots[index];
        if (slot.held) continue;
        if (slot.source) {
            if (VK(GetFenceStatus)(m_native.device, slot.fence) != VK_SUCCESS) continue;
            av_frame_free(&slot.source);
        }
        if (slot.size != extent) m_slots[index] = TRY(create_slot(extent));
        break;
    }
    if (index == m_slots.size()) {
        if (index == capacity) return Error::from_errno(EAGAIN);
        m_slots.append(TRY(create_slot(extent)));
    }
    auto& slot = *m_slots[index];
    auto command = slot.command;
    if (VK(ResetCommandBuffer)(command, 0) != VK_SUCCESS) return Error::from_errno(EIO);
    VkCommandBufferBeginInfo begin { VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO };
    begin.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (VK(BeginCommandBuffer)(command, &begin) != VK_SUCCESS) return Error::from_errno(EIO);
    VkImageMemoryBarrier2 barriers[2] {};
    for (auto& barrier : barriers) {
        barrier.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        barrier.srcStageMask = barrier.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
        barrier.srcAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
        barrier.srcQueueFamilyIndex = barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        barrier.subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 };
    }
    barriers[0].image = source.img[0]; barriers[0].oldLayout = source.layout[0];
    barriers[0].newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL; barriers[0].dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT;
    barriers[1].image = slot.image.image;
    barriers[1].oldLayout = slot.initialized ? VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL : VK_IMAGE_LAYOUT_UNDEFINED;
    barriers[1].newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL; barriers[1].dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
    VkDependencyInfo dependency { VK_STRUCTURE_TYPE_DEPENDENCY_INFO };
    dependency.imageMemoryBarrierCount = 2; dependency.pImageMemoryBarriers = barriers;
    VK(CmdPipelineBarrier2KHR)(command, &dependency);
    VkImageCopy regions[2] {};
    for (unsigned plane = 0; plane < 2; ++plane) {
        auto aspect = plane ? VK_IMAGE_ASPECT_PLANE_1_BIT : VK_IMAGE_ASPECT_PLANE_0_BIT;
        regions[plane].srcSubresource = regions[plane].dstSubresource = { static_cast<VkImageAspectFlags>(aspect), 0, 0, 1 };
        regions[plane].extent = { static_cast<u32>((frame->width + plane) >> plane), static_cast<u32>((frame->height + plane) >> plane), 1 };
    }
    VK(CmdCopyImage)(command, source.img[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
        slot.image.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 2, regions);
    barriers[0].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL; barriers[0].newLayout = source.layout[0];
    barriers[0].srcAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT; barriers[0].dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    barriers[1].oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL; barriers[1].newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    barriers[1].srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT; barriers[1].dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
    VK(CmdPipelineBarrier2KHR)(command, &dependency);
    if (VK(EndCommandBuffer)(command) != VK_SUCCESS) return Error::from_errno(EIO);
    VkSemaphoreSubmitInfo wait { VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO };
    wait.semaphore = source.sem[0]; wait.value = source.sem_value[0]; wait.stageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    VkSemaphoreSubmitInfo signal = wait; ++signal.value;
    VkCommandBufferSubmitInfo commands { VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO }; commands.commandBuffer = command;
    VkSubmitInfo2 submit { VK_STRUCTURE_TYPE_SUBMIT_INFO_2 };
    submit.waitSemaphoreInfoCount = 1; submit.pWaitSemaphoreInfos = &wait;
    submit.signalSemaphoreInfoCount = 1; submit.pSignalSemaphoreInfos = &signal;
    submit.commandBufferInfoCount = 1; submit.pCommandBufferInfos = &commands;
    if (VK(ResetFences)(m_native.device, 1, &slot.fence) != VK_SUCCESS
        || VK(QueueSubmit2KHR)(m_native.queue, 1, &submit, slot.fence) != VK_SUCCESS) return Error::from_errno(EIO);
    source.sem_value[0] = signal.value;
    slot.source = frame; frame = nullptr;
    slot.held = true; slot.initialized = true;
    // Sampling is submitted to this same graphics queue after the copy. There
    // is no CPU wait or readback between decode, snapshot and composition.
    return NonnullRefPtr<NativeVideoSurface>(adopt_ref(*new Lease(*this, index, extent, slot.image, m_loop, m_owner)));
}
#undef VK
}
