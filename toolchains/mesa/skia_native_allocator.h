/* SPDX-License-Identifier: MIT */
#pragma once
#include "include/gpu/vk/VulkanMemoryAllocator.h"
#include <new>
#include <cassert>

// Initial qualification adapter. Uses explicit Vulkan allocations, never OS
// mappings or DMA-BUF. Skia owns their lifetime; no submission or wait here.
// Dedicated allocation accounting makes this baseline intentionally measurable.
class AluminOSSkiaAllocator final : public skgpu::VulkanMemoryAllocator {
    struct Allocation {
        VkDeviceMemory memory{};
        VkDeviceSize size{};
        VkMemoryPropertyFlags properties{};
        void* mapped{};
        unsigned maps{};
        bool persistent{};
    };
    VkDevice device;
    VkPhysicalDeviceMemoryProperties heaps;
    PFN_vkGetImageMemoryRequirements image_requirements;
    PFN_vkGetBufferMemoryRequirements buffer_requirements;
    PFN_vkAllocateMemory allocate;
    PFN_vkFreeMemory free;
    PFN_vkMapMemory map;
    PFN_vkUnmapMemory unmap;
    uint64_t bytes=0;
    static Allocation* get(skgpu::VulkanBackendMemory memory) {
        return reinterpret_cast<Allocation*>(memory);
    }
    VkResult reserve(VkMemoryRequirements req, uint32_t flags, VkMemoryPropertyFlags required,
                     VkMemoryPropertyFlags preferred, VkImage image, VkBuffer buffer,
                     skgpu::VulkanBackendMemory* out) {
        *out=0;
        if (flags & kProtected_AllocationPropertyFlag) return VK_ERROR_FEATURE_NOT_PRESENT;
        uint32_t type=UINT32_MAX;
        for (uint32_t i=0;i<heaps.memoryTypeCount;i++) {
            auto p=heaps.memoryTypes[i].propertyFlags;
            // Current native host mappings are coherent. Do not advertise a
            // noncoherent mapping without implementing atom-aligned flushes.
            if ((p&VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) && !(p&VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) continue;
            if (!(req.memoryTypeBits&(1u<<i)) || (p&required)!=required) continue;
            if (type==UINT32_MAX) type=i;
            if ((p&preferred)==preferred) {type=i;break;}
        }
        if (type==UINT32_MAX) return VK_ERROR_FEATURE_NOT_PRESENT;
        if ((flags&kPersistentlyMapped_AllocationPropertyFlag) &&
            !(heaps.memoryTypes[type].propertyFlags&VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) return VK_ERROR_FEATURE_NOT_PRESENT;
        auto* a=new(std::nothrow) Allocation;
        if (!a) return VK_ERROR_OUT_OF_HOST_MEMORY;
        VkMemoryDedicatedAllocateInfo dedicated{};
        dedicated.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO;
        dedicated.image=image;dedicated.buffer=buffer;
        VkMemoryAllocateInfo info{};info.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        info.pNext=&dedicated;info.allocationSize=req.size;info.memoryTypeIndex=type;
        VkResult result=allocate(device,&info,nullptr,&a->memory);
        if (result!=VK_SUCCESS) {delete a;return result;}
        a->size=req.size;a->properties=heaps.memoryTypes[type].propertyFlags;
        a->persistent=(flags&kPersistentlyMapped_AllocationPropertyFlag)!=0;
        if (a->persistent) {
            result=map(device,a->memory,0,a->size,0,&a->mapped);
            if (result!=VK_SUCCESS) {free(device,a->memory,nullptr);delete a;return result;}
        }
        bytes+=a->size;*out=reinterpret_cast<skgpu::VulkanBackendMemory>(a);return VK_SUCCESS;
    }
public:
    AluminOSSkiaAllocator(VkDevice d,VkPhysicalDeviceMemoryProperties p,PFN_vkGetDeviceProcAddr proc)
        :device(d),heaps(p) {
#define LOAD(member,name) member=reinterpret_cast<PFN_vk##name>(proc(device,"vk" #name));assert(member)
        LOAD(image_requirements,GetImageMemoryRequirements);LOAD(buffer_requirements,GetBufferMemoryRequirements);
        LOAD(allocate,AllocateMemory);LOAD(free,FreeMemory);LOAD(map,MapMemory);LOAD(unmap,UnmapMemory);
#undef LOAD
    }
    ~AluminOSSkiaAllocator() override {assert(bytes==0);}
    VkResult allocateImageMemory(VkImage image,uint32_t flags,skgpu::VulkanBackendMemory* out) override {
        VkMemoryRequirements req{};image_requirements(device,image,&req);
        return reserve(req,flags,VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,0,image,VK_NULL_HANDLE,out);
    }
    VkResult allocateBufferMemory(VkBuffer buffer,BufferUsage usage,uint32_t flags,skgpu::VulkanBackendMemory* out) override {
        VkMemoryRequirements req{};buffer_requirements(device,buffer,&req);
        bool host=usage!=BufferUsage::kGpuOnly;
        VkMemoryPropertyFlags required=host ? VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT : VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT;
        VkMemoryPropertyFlags preferred=usage==BufferUsage::kTransfersFromGpuToCpu ? VK_MEMORY_PROPERTY_HOST_CACHED_BIT : 0;
        return reserve(req,flags,required,preferred,VK_NULL_HANDLE,buffer,out);
    }
    void getAllocInfo(const skgpu::VulkanBackendMemory& memory,skgpu::VulkanAlloc* out) const override {
        auto* a=get(memory);*out={};out->fMemory=a->memory;out->fSize=a->size;out->fBackendMemory=memory;
        if (a->properties&VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) out->fFlags|=skgpu::VulkanAlloc::kMappable_Flag;
    }
    VkResult mapMemory(const skgpu::VulkanBackendMemory& memory,void** out) override {
        auto* a=get(memory);*out=nullptr;
        if (!(a->properties&VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) return VK_ERROR_MEMORY_MAP_FAILED;
        if (!a->mapped) {auto result=map(device,a->memory,0,a->size,0,&a->mapped);if(result!=VK_SUCCESS)return result;}
        ++a->maps;*out=a->mapped;return VK_SUCCESS;
    }
    void unmapMemory(const skgpu::VulkanBackendMemory& memory) override {
        auto* a=get(memory);assert(a->maps);--a->maps;
        if (!a->maps&&!a->persistent) {unmap(device,a->memory);a->mapped=nullptr;}
    }
    void freeMemory(const skgpu::VulkanBackendMemory& memory) override {
        auto* a=get(memory);if (a->mapped) unmap(device,a->memory);
        free(device,a->memory,nullptr);bytes-=a->size;delete a;
    }
    std::pair<uint64_t,uint64_t> totalAllocatedAndUsedMemory() const override {return {bytes,bytes};}
};
