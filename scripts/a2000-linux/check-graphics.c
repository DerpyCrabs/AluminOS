/* SPDX-License-Identifier: MIT */
/* Offscreen GR probe. graphics.py turns these three shaders into SPIR-V. */
/* GLSL vert triangle
#version 450
layout(location=0) out vec3 color;
void main() {
    const vec2 p[] = vec2[](vec2(-.75,-.75), vec2(.75,-.75), vec2(0,.75));
    gl_Position = vec4(p[gl_VertexIndex], 0, 1);
    color = mat3(1)[gl_VertexIndex];
}
*/
/* GLSL frag gradient
#version 450
layout(location=0) in vec3 color;
layout(location=0) out vec4 pixel;
void main() { pixel = vec4(color, 1); }
*/
/* GLSL frag mirror
#version 450
layout(set=0, binding=0) uniform sampler2D source;
layout(location=0) out vec4 pixel;
void main() {
    vec2 uv = gl_FragCoord.xy / vec2(textureSize(source, 0));
    pixel = texture(source, vec2(1.0 - uv.x, uv.y));
}
*/

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <vulkan/vulkan.h>
#include "triangle.h"
#include "gradient.h"
#include "mirror.h"

static const char *backend = "NVK";

#define CHECK(call) do { VkResult result = (call); if (result != VK_SUCCESS) { \
    fprintf(stderr, "A2000: %s GRAPHICS FAIL %s returned %d\n", backend, #call, result); \
    exit(EXIT_FAILURE); } } while (0)

enum { SIDE = 64, BYTES = SIDE * SIDE * 4 };
static const VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
static const VkImageSubresourceRange color = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
static VkDevice dev;
static VkPhysicalDeviceMemoryProperties heaps;

static VkDeviceMemory allocate(VkMemoryRequirements req, VkMemoryPropertyFlags flags, VkImage image)
{
    for (uint32_t i = 0; i < heaps.memoryTypeCount; ++i) {
        if (!(req.memoryTypeBits & (1u << i)) || (heaps.memoryTypes[i].propertyFlags & flags) != flags)
            continue;
        VkDeviceMemory memory;
        VkMemoryDedicatedAllocateInfo dedicated = {
            .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO, .image = image};
        VkMemoryAllocateInfo info = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            .pNext = image ? &dedicated : NULL, .allocationSize = req.size, .memoryTypeIndex = i};
        CHECK(vkAllocateMemory(dev, &info, NULL, &memory));
        return memory;
    }
    fprintf(stderr, "No memory type for mask=%x flags=%x\n", req.memoryTypeBits, flags);
    exit(EXIT_FAILURE);
}

static VkShaderModule shader(const uint32_t *code, size_t size)
{
    VkShaderModule module;
    VkShaderModuleCreateInfo info = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = size, .pCode = code};
    CHECK(vkCreateShaderModule(dev, &info, NULL, &module));
    return module;
}

static VkPipeline pipeline(VkPipelineLayout layout, VkShaderModule vs, VkShaderModule fs)
{
    VkPipelineShaderStageCreateInfo stages[] = {
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vs, .pName = "main"},
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
         .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fs, .pName = "main"}};
    VkPipelineVertexInputStateCreateInfo inputs = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo assembly = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
    VkViewport viewport = {0, 0, SIDE, SIDE, 0, 1};
    VkRect2D rect = {{0, 0}, {SIDE, SIDE}};
    VkPipelineViewportStateCreateInfo view = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        .viewportCount = 1, .pViewports = &viewport, .scissorCount = 1, .pScissors = &rect};
    VkPipelineRasterizationStateCreateInfo raster = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .polygonMode = VK_POLYGON_MODE_FILL, .lineWidth = 1};
    VkPipelineMultisampleStateCreateInfo samples = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT};
    VkPipelineColorBlendAttachmentState rgba = {.colorWriteMask = 15};
    VkPipelineColorBlendStateCreateInfo blend = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &rgba};
    VkPipelineRenderingCreateInfo rendering = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
        .colorAttachmentCount = 1, .pColorAttachmentFormats = &format};
    VkGraphicsPipelineCreateInfo info = {.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        .pNext = &rendering, .stageCount = 2, .pStages = stages, .pVertexInputState = &inputs,
        .pInputAssemblyState = &assembly, .pViewportState = &view, .pRasterizationState = &raster,
        .pMultisampleState = &samples, .pColorBlendState = &blend, .layout = layout};
    VkPipeline result_pipeline;
    CHECK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &info, NULL, &result_pipeline));
    return result_pipeline;
}

static void transition(VkCommandBuffer cmd, VkImage image, VkImageLayout old, VkImageLayout next,
                       VkPipelineStageFlags src, VkAccessFlags before,
                       VkPipelineStageFlags dst, VkAccessFlags after)
{
    VkImageMemoryBarrier barrier = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = before, .dstAccessMask = after, .oldLayout = old, .newLayout = next,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = image, .subresourceRange = color};
    vkCmdPipelineBarrier(cmd, src, dst, 0, 0, NULL, 0, NULL, 1, &barrier);
}

static void verify(const unsigned char *data, int pass)
{
    // At pixel centers, barycentric weights for (8,8), (56,8), (32,56)
    // have denominator 192. No center falls exactly on an edge.
    int inside = 0;
    for (int y = 0; y < SIDE; ++y) {
        for (int x = 0; x < SIDE; ++x) {
            int u = pass ? SIDE - 1 - x : x;
            int w[] = {237 - 4*u - 2*y, 4*u - 2*y - 15, 4*y - 30};
            int hit = w[0] > 0 && w[1] > 0 && w[2] > 0;
            int expected[] = {255 * pass, 0, 255 * pass, 255};
            inside += hit;
            if (hit)
                for (int c = 0; c < 3; ++c)
                    expected[c] = (255 * w[c] + 96) / 192;
            for (int c = 0; c < 4; ++c) {
                int got = data[4 * (y * SIDE + x) + c];
                // Allow one UNORM rounding unit for interpolated components.
                if (abs(got - expected[c]) > (hit && c < 3)) {
                    fprintf(stderr, "A2000: %s GRAPHICS FAIL pass=%d pixel=%d,%d c=%d got=%d expected=%d\n",
                            backend, pass, x, y, c, got, expected[c]);
                    exit(EXIT_FAILURE);
                }
            }
        }
    }
    printf("A2000: %s %s PASS inside=%d outside=%d\n", backend,
           pass ? "TEXTURE" : "TRIANGLE", inside, SIDE * SIDE - inside);
}

static void draw(VkQueue queue, uint32_t family)
{
    VkImage images[2];
    VkDeviceMemory memory[2];
    VkImageView views[2];
    VkMemoryRequirements req;
    for (int i = 0; i < 2; ++i) {
        VkImageCreateInfo image = {.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
            .imageType = VK_IMAGE_TYPE_2D, .format = format, .extent = {SIDE, SIDE, 1},
            .mipLevels = 1, .arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT,
            .tiling = VK_IMAGE_TILING_OPTIMAL, .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
                VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT};
        CHECK(vkCreateImage(dev, &image, NULL, &images[i]));
        vkGetImageMemoryRequirements(dev, images[i], &req);
        // The first pass writes a dedicated color attachment. The second
        // samples it into an ordinary image. Read both back pixel by pixel.
        memory[i] = allocate(req, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, i ? VK_NULL_HANDLE : images[i]);
        CHECK(vkBindImageMemory(dev, images[i], memory[i], 0));
        VkImageViewCreateInfo view = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            .image = images[i], .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = format,
            .subresourceRange = color};
        CHECK(vkCreateImageView(dev, &view, NULL, &views[i]));
    }

    VkBuffer buffer;
    VkBufferCreateInfo readback = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
        .size = BYTES, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT};
    CHECK(vkCreateBuffer(dev, &readback, NULL, &buffer));
    vkGetBufferMemoryRequirements(dev, buffer, &req);
    VkDeviceMemory host = allocate(req, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT, VK_NULL_HANDLE);
    CHECK(vkBindBufferMemory(dev, buffer, host, 0));
    void *mapped;
    CHECK(vkMapMemory(dev, host, 0, VK_WHOLE_SIZE, 0, &mapped));

    VkDescriptorSetLayoutBinding binding = {.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT};
    VkDescriptorSetLayoutCreateInfo descriptors = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        .bindingCount = 1, .pBindings = &binding};
    VkDescriptorSetLayout sets;
    CHECK(vkCreateDescriptorSetLayout(dev, &descriptors, NULL, &sets));
    VkPipelineLayoutCreateInfo layout_info = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .setLayoutCount = 1, .pSetLayouts = &sets};
    VkPipelineLayout layout;
    CHECK(vkCreatePipelineLayout(dev, &layout_info, NULL, &layout));
    VkDescriptorPoolSize size = {binding.descriptorType, 1};
    VkDescriptorPoolCreateInfo pool_info = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
        .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &size};
    VkDescriptorPool pool;
    CHECK(vkCreateDescriptorPool(dev, &pool_info, NULL, &pool));
    VkDescriptorSetAllocateInfo alloc = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
        .descriptorPool = pool, .descriptorSetCount = 1, .pSetLayouts = &sets};
    VkDescriptorSet set;
    CHECK(vkAllocateDescriptorSets(dev, &alloc, &set));
    VkSamplerCreateInfo nearest = {.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
        .magFilter = VK_FILTER_NEAREST, .minFilter = VK_FILTER_NEAREST};
    VkSampler sampler;
    CHECK(vkCreateSampler(dev, &nearest, NULL, &sampler));
    VkDescriptorImageInfo texture = {sampler, views[0], VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
    VkWriteDescriptorSet write = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
        .dstSet = set, .descriptorCount = 1, .descriptorType = binding.descriptorType, .pImageInfo = &texture};
    vkUpdateDescriptorSets(dev, 1, &write, 0, NULL);

    VkCommandPoolCreateInfo commands = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .queueFamilyIndex = family};
    VkCommandPool command_pool;
    CHECK(vkCreateCommandPool(dev, &commands, NULL, &command_pool));
    VkCommandBufferAllocateInfo cb = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = command_pool, .commandBufferCount = 1};
    VkCommandBuffer cmd;
    CHECK(vkAllocateCommandBuffers(dev, &cb, &cmd));
    VkShaderModule vs = shader(triangle, sizeof(triangle));
    VkFenceCreateInfo fence_info = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    for (int pass = 0; pass < 2; ++pass) {
        VkShaderModule fs = pass ? shader(mirror, sizeof(mirror)) : shader(gradient, sizeof(gradient));
        VkPipeline graphics = pipeline(layout, vs, fs);
        VkFence fence;
        CHECK(vkCreateFence(dev, &fence_info, NULL, &fence));
        VkCommandBufferBeginInfo begin = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
        CHECK(vkBeginCommandBuffer(cmd, &begin));
        transition(cmd, images[pass], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                   VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, 0, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                   VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT);
        if (pass)
            transition(cmd, images[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                       VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_READ_BIT,
                       VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_ACCESS_SHADER_READ_BIT);
        VkRenderingAttachmentInfo target = {.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
            .imageView = views[pass], .imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
            .clearValue.color.float32 = {pass, 0, pass, 1}};
        VkRenderingInfo rendering = {.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
            .renderArea.extent = {SIDE, SIDE}, .layerCount = 1,
            .colorAttachmentCount = 1, .pColorAttachments = &target};
        vkCmdBeginRendering(cmd, &rendering);
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, graphics);
        if (pass)
            vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, layout, 0, 1, &set, 0, NULL);
        vkCmdDraw(cmd, 3, 1, 0, 0);
        vkCmdEndRendering(cmd);
        transition(cmd, images[pass], VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                   VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                   VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_READ_BIT);
        VkBufferImageCopy copy = {.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
            .imageExtent = {SIDE, SIDE, 1}};
        vkCmdCopyImageToBuffer(cmd, images[pass], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, buffer, 1, &copy);
        VkMemoryBarrier barrier = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
            .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT};
        vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                             0, 1, &barrier, 0, NULL, 0, NULL);
        CHECK(vkEndCommandBuffer(cmd));
        VkSubmitInfo submit = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
            .commandBufferCount = 1, .pCommandBuffers = &cmd};
        CHECK(vkQueueSubmit(queue, 1, &submit, fence));
        CHECK(vkWaitForFences(dev, 1, &fence, VK_TRUE, 5000000000ull));
        VkMappedMemoryRange range = {.sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE,
            .memory = host, .size = VK_WHOLE_SIZE};
        CHECK(vkInvalidateMappedMemoryRanges(dev, 1, &range));
        verify(mapped, pass);
        CHECK(vkResetCommandPool(dev, command_pool, 0));
        vkDestroyFence(dev, fence, NULL);
        vkDestroyPipeline(dev, graphics, NULL);
        vkDestroyShaderModule(dev, fs, NULL);
    }
    vkDestroyShaderModule(dev, vs, NULL);
    vkDestroyCommandPool(dev, command_pool, NULL);
    vkDestroyDescriptorPool(dev, pool, NULL);
    vkDestroySampler(dev, sampler, NULL);
    vkDestroyPipelineLayout(dev, layout, NULL);
    vkDestroyDescriptorSetLayout(dev, sets, NULL);
    vkUnmapMemory(dev, host);
    vkDestroyBuffer(dev, buffer, NULL);
    vkFreeMemory(dev, host, NULL);
    for (int i = 0; i < 2; ++i) {
        vkDestroyImageView(dev, views[i], NULL);
        vkDestroyImage(dev, images[i], NULL);
        vkFreeMemory(dev, memory[i], NULL);
    }
}

int main(int argc, char **argv)
{
    struct stat status;
    const int vendor = argc == 2 && !strcmp(argv[1], "--nvidia");
    if (vendor)
        backend = "NVIDIA";
    else if (argc != 2 || stat(argv[1], &status) || !S_ISCHR(status.st_mode))
        return 2;
    setbuf(stdout, NULL);
    VkApplicationInfo app = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
        .pApplicationName = "Nova graphics", .apiVersion = VK_API_VERSION_1_3};
    VkInstanceCreateInfo create = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        .pApplicationInfo = &app};
    VkInstance instance;
    CHECK(vkCreateInstance(&create, NULL, &instance));
    VkPhysicalDevice gpu;
    uint32_t count = 1;
    CHECK(vkEnumeratePhysicalDevices(instance, &count, &gpu));
    if (count != 1)
        return 1;
    VkPhysicalDevicePCIBusInfoPropertiesEXT pci = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PCI_BUS_INFO_PROPERTIES_EXT};
    VkPhysicalDeviceDrmPropertiesEXT drm = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT, .pNext = &pci};
    VkPhysicalDeviceDriverProperties driver = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES, .pNext = &drm};
    VkPhysicalDeviceProperties2 info = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, .pNext = &driver};
    vkGetPhysicalDeviceProperties2(gpu, &info);
    const VkPhysicalDeviceProperties *p = &info.properties;
    if (p->vendorID != 0x10de || p->deviceID != 0x2531 ||
        p->deviceType != VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ||
        (vendor ? (driver.driverID != VK_DRIVER_ID_NVIDIA_PROPRIETARY ||
                   strcmp(driver.driverName, "NVIDIA") || pci.pciDomain != 0 ||
                   pci.pciBus != 1 || pci.pciDevice != 0 || pci.pciFunction != 0) :
                  (driver.driverID != VK_DRIVER_ID_MESA_NVK || strcmp(driver.driverName, "NVK") ||
                   !drm.hasRender || drm.renderMajor != major(status.st_rdev) ||
                   drm.renderMinor != minor(status.st_rdev)))) {
        fprintf(stderr, "A2000: %s GRAPHICS FAIL wrong GPU, driver or node: %s (%s)\n", backend,
                p->deviceName, driver.driverName);
        return 1;
    }
    vkGetPhysicalDeviceMemoryProperties(gpu, &heaps);
    VkQueueFamilyProperties families[16];
    vkGetPhysicalDeviceQueueFamilyProperties(gpu, &count, NULL);
    if (!count || count > 16)
        return 1;
    vkGetPhysicalDeviceQueueFamilyProperties(gpu, &count, families);
    uint32_t family = 0;
    while (family < count && !(families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT))
        ++family;
    if (family == count)
        return 1;
    if (vendor) {
        uint32_t v = p->driverVersion;
        printf("driverID = DRIVER_ID_NVIDIA_PROPRIETARY\ndeviceID = %#x\n"
               "deviceName = %s\ndriverVersion = %u.%u.%u.%u\n",
               p->deviceID, p->deviceName, v >> 22, (v >> 14) & 255, (v >> 6) & 255, v & 63);
        printf("A2000: NVIDIA GRAPHICS DEVICE pci=%04x:%02x:%02x.%x driver=%s family=%u\n",
               pci.pciDomain, pci.pciBus, pci.pciDevice, pci.pciFunction, driver.driverName, family);
    } else {
        printf("A2000: NVK GRAPHICS DEVICE pci=%04x:%02x:%02x.%x render=%u:%u driver=%s family=%u\n",
               pci.pciDomain, pci.pciBus, pci.pciDevice, pci.pciFunction,
               major(status.st_rdev), minor(status.st_rdev), driver.driverName, family);
    }
    float priority = 1;
    VkDeviceQueueCreateInfo q = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
        .queueFamilyIndex = family, .queueCount = 1, .pQueuePriorities = &priority};
    VkPhysicalDeviceDynamicRenderingFeatures dynamic = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_FEATURES, .dynamicRendering = VK_TRUE};
    VkDeviceCreateInfo device = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .pNext = &dynamic, .queueCreateInfoCount = 1, .pQueueCreateInfos = &q};
    CHECK(vkCreateDevice(gpu, &device, NULL, &dev));
    VkQueue queue;
    vkGetDeviceQueue(dev, family, 0, &queue);
    draw(queue, family);
    vkDestroyDevice(dev, NULL);
    vkDestroyInstance(instance, NULL);
    printf("A2000: %s GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n", backend);
    return 0;
}
