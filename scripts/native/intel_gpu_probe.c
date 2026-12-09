// Small headless hardware exercise, not an AluminOS Intel driver.
#include <vulkan/vulkan.h>
#include <stdint.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CHECK(x) do { VkResult r=(x); if(r!=VK_SUCCESS) {fprintf(stderr,"%s: %d\n",#x,r);exit(1);} } while(0)
/* Read only the display registers used by the active single-pipe guest. */
static int display_snapshot(const char *resource) {
    const unsigned offsets[] = {0x60050,0x60064,0x44404,0x44408,0x4440c,
        0x7003c,0x4438c,0x45008,0x70240,0x7027c,0x7026c,0x70180,
        0x70188,0x701cc,0x7019c,0x701ac,0x45270};
    const size_t size = 0x80000;
    int fd = open(resource, O_RDONLY);
    if (fd < 0) { perror(resource); return 1; }
    void *base = mmap(NULL,size,PROT_READ,MAP_SHARED,fd,0);
    close(fd);
    if (base == MAP_FAILED) { perror("display BAR"); return 1; }
    for (size_t i = 0; i < sizeof(offsets)/sizeof(offsets[0]); i++) {
        volatile const uint32_t *reg = (volatile const uint32_t *)((const char *)base + offsets[i]);
        printf("IGD MMIO %05x=%08x\n", offsets[i], *reg);
    }
    return munmap(base,size) != 0;
}
int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1],"--display-registers"))
        return display_snapshot(argv[2]);
    if (argc != 1) return 1;
    VkInstance instance;
    VkApplicationInfo app={.sType=VK_STRUCTURE_TYPE_APPLICATION_INFO,.pApplicationName="AluminOS IGD qualification",.apiVersion=VK_API_VERSION_1_1};
    VkInstanceCreateInfo ic={.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,.pApplicationInfo=&app};
    CHECK(vkCreateInstance(&ic,NULL,&instance));
    uint32_t count=0;CHECK(vkEnumeratePhysicalDevices(instance,&count,NULL));
    if(count!=1) {fprintf(stderr,"expected exactly one hardware GPU, got %u\n",count);return 1;}
    VkPhysicalDevice physical;CHECK(vkEnumeratePhysicalDevices(instance,&count,&physical));
    VkPhysicalDeviceProperties props;vkGetPhysicalDeviceProperties(physical,&props);
    if(props.vendorID!=0x8086 || (props.deviceID!=0x7d51 && props.deviceID!=0xb080) || props.deviceType!=VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) return 1;
    printf("IGD DEVICE vendor=%04x device=%04x type=%u name=%s\n",props.vendorID,props.deviceID,props.deviceType,props.deviceName);
    vkGetPhysicalDeviceQueueFamilyProperties(physical,&count,NULL);
    VkQueueFamilyProperties *families=calloc(count,sizeof(*families));if(!families)return 1;
    vkGetPhysicalDeviceQueueFamilyProperties(physical,&count,families);
    uint32_t family=0;while(family<count && !(families[family].queueFlags&VK_QUEUE_GRAPHICS_BIT))family++;
    if(family==count)return 1;
    free(families);
    float priority=1;
    VkDeviceQueueCreateInfo qc={.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,.queueFamilyIndex=family,.queueCount=1,.pQueuePriorities=&priority};
    VkDeviceCreateInfo dc={.sType=VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,.queueCreateInfoCount=1,.pQueueCreateInfos=&qc};
    VkDevice device;CHECK(vkCreateDevice(physical,&dc,NULL,&device));
    VkQueue queue;vkGetDeviceQueue(device,family,0,&queue);
    VkBufferCreateInfo bc={.sType=VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,.size=1024*1024,.usage=VK_BUFFER_USAGE_TRANSFER_DST_BIT,.sharingMode=VK_SHARING_MODE_EXCLUSIVE};
    VkBuffer buffer;CHECK(vkCreateBuffer(device,&bc,NULL,&buffer));
    VkMemoryRequirements req;vkGetBufferMemoryRequirements(device,buffer,&req);
    VkPhysicalDeviceMemoryProperties memory;vkGetPhysicalDeviceMemoryProperties(physical,&memory);
    uint32_t mi=0;for(;mi<memory.memoryTypeCount;mi++) if((req.memoryTypeBits&(1u<<mi)) && (memory.memoryTypes[mi].propertyFlags&VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT))break;
    if(mi==memory.memoryTypeCount)return 1;
    VkMemoryAllocateInfo ma={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,.allocationSize=req.size,.memoryTypeIndex=mi};
    VkDeviceMemory allocation;CHECK(vkAllocateMemory(device,&ma,NULL,&allocation));CHECK(vkBindBufferMemory(device,buffer,allocation,0));
    uint32_t *data;CHECK(vkMapMemory(device,allocation,0,VK_WHOLE_SIZE,0,(void**)&data));
    VkMappedMemoryRange range={.sType=VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,.memory=allocation,.offset=0,.size=VK_WHOLE_SIZE};
    VkCommandPoolCreateInfo pc={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,.flags=VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,.queueFamilyIndex=family};
    VkCommandPool pool;CHECK(vkCreateCommandPool(device,&pc,NULL,&pool));
    VkCommandBufferAllocateInfo ca={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=pool,.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1};
    VkCommandBuffer command;CHECK(vkAllocateCommandBuffers(device,&ca,&command));
    VkFenceCreateInfo fc={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};VkFence fence;CHECK(vkCreateFence(device,&fc,NULL,&fence));
    const uint32_t patterns[]={0x12345678,0xa5c39e17,0xdeadbeef};
    for(unsigned cycle=0;cycle<3;cycle++) {
        memset(data,0,bc.size);CHECK(vkFlushMappedMemoryRanges(device,1,&range));
        CHECK(vkResetCommandBuffer(command,0));
        VkCommandBufferBeginInfo begin={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,.flags=VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
        CHECK(vkBeginCommandBuffer(command,&begin));vkCmdFillBuffer(command,buffer,0,bc.size,patterns[cycle]);
        VkMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_MEMORY_BARRIER,.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,.dstAccessMask=VK_ACCESS_HOST_READ_BIT};
        vkCmdPipelineBarrier(command,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_HOST_BIT,0,1,&barrier,0,NULL,0,NULL);
        CHECK(vkEndCommandBuffer(command));
        VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&command};
        CHECK(vkQueueSubmit(queue,1,&submit,fence));CHECK(vkWaitForFences(device,1,&fence,VK_TRUE,10000000000ull));
        CHECK(vkInvalidateMappedMemoryRanges(device,1,&range));
        for(unsigned i=0;i<bc.size/4;i++)if(data[i]!=patterns[cycle]) {fprintf(stderr,"readback mismatch word=%u\n",i);return 1;}
        printf("IGD FILL cycle=%u bytes=%llu pattern=%08x verified=1\n",cycle,(unsigned long long)bc.size,patterns[cycle]);
        CHECK(vkResetFences(device,1,&fence));
    }
    CHECK(vkDeviceWaitIdle(device));vkUnmapMemory(device,allocation);vkDestroyFence(device,fence,NULL);vkDestroyCommandPool(device,pool,NULL);
    vkDestroyBuffer(device,buffer,NULL);vkFreeMemory(device,allocation,NULL);vkDestroyDevice(device,NULL);vkDestroyInstance(instance,NULL);
    puts("IGD GPU PASS operations=3 bytes=3145728");return 0;
}
