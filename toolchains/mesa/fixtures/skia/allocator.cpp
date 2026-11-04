/* SPDX-License-Identifier: MIT */
#include "skia_native_allocator.h"
#include <cstring>
#include <cstdlib>
static unsigned allocated,freed,mapped,unmapped,selected;
static bool fail_alloc,fail_map;
static char storage[4096];
static void VKAPI_CALL image_req(VkDevice,VkImage,VkMemoryRequirements* r){*r={4096,256,7};}
static void VKAPI_CALL buffer_req(VkDevice,VkBuffer,VkMemoryRequirements* r){*r={4096,256,7};}
static VkResult VKAPI_CALL alloc(VkDevice,const VkMemoryAllocateInfo* i,const VkAllocationCallbacks*,VkDeviceMemory* out){
    selected=i->memoryTypeIndex;
    auto* d=static_cast<const VkMemoryDedicatedAllocateInfo*>(i->pNext);assert(d&&(d->image||d->buffer));
    if(fail_alloc)return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    ++allocated;*out=reinterpret_cast<VkDeviceMemory>(uintptr_t(allocated));return VK_SUCCESS;
}
static void VKAPI_CALL release(VkDevice,VkDeviceMemory,const VkAllocationCallbacks*){++freed;}
static VkResult VKAPI_CALL map(VkDevice,VkDeviceMemory,VkDeviceSize,VkDeviceSize,VkMemoryMapFlags,void** out){
    if(fail_map)return VK_ERROR_MEMORY_MAP_FAILED;
    ++mapped;*out=storage;return VK_SUCCESS;
}
static void VKAPI_CALL unmap(VkDevice,VkDeviceMemory){++unmapped;}
static PFN_vkVoidFunction VKAPI_CALL proc(VkDevice,const char* name){
#define ENTRY(n,f) if(!strcmp(name,"vk" #n))return reinterpret_cast<PFN_vkVoidFunction>(f)
    ENTRY(GetImageMemoryRequirements,image_req);ENTRY(GetBufferMemoryRequirements,buffer_req);
    ENTRY(AllocateMemory,alloc);ENTRY(FreeMemory,release);ENTRY(MapMemory,map);ENTRY(UnmapMemory,unmap);
#undef ENTRY
    return nullptr;
}
int main(){
    VkPhysicalDeviceMemoryProperties h{};h.memoryTypeCount=3;
    h.memoryTypes[0].propertyFlags=VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT;
    h.memoryTypes[1].propertyFlags=VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    h.memoryTypes[2].propertyFlags=h.memoryTypes[1].propertyFlags|VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
    AluminOSSkiaAllocator a({},h,proc);skgpu::VulkanBackendMemory memory=0;
    auto image=reinterpret_cast<VkImage>(uintptr_t(1));auto buffer=reinterpret_cast<VkBuffer>(uintptr_t(2));
    assert(a.allocateImageMemory(image,0,&memory)==VK_SUCCESS&&selected==0);
    skgpu::VulkanAlloc info{};a.getAllocInfo(memory,&info);assert(info.fSize==4096&&info.fOffset==0&&!info.fFlags);
    void* ptr=nullptr;assert(a.mapMemory(memory,&ptr)==VK_ERROR_MEMORY_MAP_FAILED);
    a.freeMemory(memory);assert(a.totalAllocatedAndUsedMemory().first==0);
    assert(a.allocateBufferMemory(buffer,AluminOSSkiaAllocator::BufferUsage::kTransfersFromGpuToCpu,4,&memory)==VK_SUCCESS&&selected==2);
    assert(mapped==1);assert(a.mapMemory(memory,&ptr)==VK_SUCCESS&&ptr==storage);
    assert(a.mapMemory(memory,&ptr)==VK_SUCCESS);a.unmapMemory(memory);a.unmapMemory(memory);
    assert(mapped==1&&unmapped==0);a.freeMemory(memory);assert(unmapped==1);
    assert(a.allocateBufferMemory(buffer,AluminOSSkiaAllocator::BufferUsage::kCpuWritesGpuReads,0,&memory)==VK_SUCCESS&&selected==1);
    assert(a.mapMemory(memory,&ptr)==VK_SUCCESS);a.unmapMemory(memory);assert(unmapped==2);a.freeMemory(memory);
    fail_alloc=true;assert(a.allocateImageMemory(image,0,&memory)==VK_ERROR_OUT_OF_DEVICE_MEMORY&&!memory);fail_alloc=false;
    fail_map=true;assert(a.allocateBufferMemory(buffer,AluminOSSkiaAllocator::BufferUsage::kCpuWritesGpuReads,4,&memory)==VK_ERROR_MEMORY_MAP_FAILED&&!memory);fail_map=false;
    assert(a.allocateImageMemory(image,8,&memory)==VK_ERROR_FEATURE_NOT_PRESENT&&!memory);
    assert(a.allocateBufferMemory(buffer,AluminOSSkiaAllocator::BufferUsage::kGpuOnly,4,&memory)==VK_ERROR_FEATURE_NOT_PRESENT&&!memory);
    assert(allocated==freed&&a.totalAllocatedAndUsedMemory().first==0);
    h.memoryTypeCount=1;h.memoryTypes[0].propertyFlags=VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT|VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;
    AluminOSSkiaAllocator noncoherent({},h,proc);
    assert(noncoherent.allocateImageMemory(image,0,&memory)==VK_ERROR_FEATURE_NOT_PRESENT);
    h.memoryTypeCount=0;AluminOSSkiaAllocator empty({},h,proc);
    assert(empty.allocateImageMemory(image,0,&memory)==VK_ERROR_FEATURE_NOT_PRESENT);
}
