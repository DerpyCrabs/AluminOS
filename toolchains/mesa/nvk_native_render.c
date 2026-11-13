/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_device.h"
#include "nvk_image.h"
#include "nvk_device_memory.h"
#include "nvk_native_triangle.h"
#include <stdio.h>
#include <string.h>

static VkResult allocate_for(struct vk_device_dispatch_table *vk, VkDevice device,
                             const VkPhysicalDeviceMemoryProperties *heaps,
                             const VkMemoryRequirements *requirements,
                             VkMemoryPropertyFlags flags, VkImage dedicated_image, VkDeviceMemory *out)
{
   for (unsigned i = 0; i < heaps->memoryTypeCount; i++) {
      if (!(requirements->memoryTypeBits & (1u << i)) ||
          (heaps->memoryTypes[i].propertyFlags & flags) != flags) continue;
      VkMemoryDedicatedAllocateInfo dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,.image=dedicated_image};
      VkMemoryAllocateInfo info = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
         .pNext=dedicated_image?&dedicated:NULL, .allocationSize = requirements->size, .memoryTypeIndex = i };
      return vk->AllocateMemory(device, &info, NULL, out);
   }
   return VK_ERROR_FEATURE_NOT_PRESENT;
}

static bool render_qualification(VkDevice device, VkQueue queue,
                                      const VkPhysicalDeviceMemoryProperties *heaps,
                                      unsigned generation, bool display, uint32_t output)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   struct aluminos_nvk_scanout target = {0};
   struct aluminos_nvk_scanout_info mode = {0};
   if (display && aluminos_nvk_present_output_info(device, output, &mode) != VK_SUCCESS) return false;
   const uint32_t width = display ? mode.width : 64 + 32 * generation, height = display ? mode.height : 64;
   const uint32_t pitch = display ? mode.pitch : width * 4;
   const uint64_t bytes = display ? mode.size : (uint64_t)pitch * height;
   uint64_t stamp = 0;
   VkImage image = VK_NULL_HANDLE;
   VkImageView view = VK_NULL_HANDLE;
   VkDeviceMemory image_memory = VK_NULL_HANDLE, host_memory = VK_NULL_HANDLE;
   VkBuffer readback = VK_NULL_HANDLE;
   VkRenderPass pass = VK_NULL_HANDLE;
   VkFramebuffer framebuffer = VK_NULL_HANDLE;
   VkShaderModule shaders[2] = {0};
   VkPipelineLayout layout = VK_NULL_HANDLE;
   VkPipeline pipeline = VK_NULL_HANDLE;
   VkCommandPool pool = VK_NULL_HANDLE;
   VkCommandBuffer cmd = VK_NULL_HANDLE;
   VkFence fence = VK_NULL_HANDLE;
   void *mapped = NULL;
   bool ok = false;
   VkResult result;
#define NEED(name) if (!vk->name) { fprintf(stderr, "NVK render missing " #name "\n"); goto finish; }
   NEED(CreateImage); NEED(DestroyImage); NEED(GetImageMemoryRequirements); NEED(BindImageMemory);
   NEED(CreateImageView); NEED(DestroyImageView); NEED(CreateRenderPass); NEED(DestroyRenderPass);
   NEED(CreateFramebuffer); NEED(DestroyFramebuffer); NEED(CreateShaderModule); NEED(DestroyShaderModule);
   NEED(CreatePipelineLayout); NEED(DestroyPipelineLayout); NEED(CreateGraphicsPipelines); NEED(DestroyPipeline);
   NEED(CmdBeginRenderPass); NEED(CmdEndRenderPass); NEED(CmdBindPipeline); NEED(CmdPushConstants); NEED(CmdDraw);
   NEED(CmdCopyImageToBuffer); NEED(ResetCommandBuffer); NEED(ResetFences); NEED(CmdCopyBuffer);
#undef NEED
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) { fprintf(stderr, "NVK render " #call " failed: %d\n", result); goto finish; } } while (0)
   if (display) {
      CHECK(aluminos_nvk_present_output_acquire(device, output, &target));
      if (memcmp(&target.info, &mode, sizeof(mode)) != 0) goto finish;
      void *forbidden = NULL;
      if (vk->MapMemory(device, target.memory, 0, bytes, 0, &forbidden) != VK_ERROR_MEMORY_MAP_FAILED) goto finish;
   }
   fprintf(stderr, "NVK render: resources %ux%u display=%u\n", width, height, display);
   VkImageCreateInfo image_info = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType = VK_IMAGE_TYPE_2D, .format = display ? mode.format : VK_FORMAT_R8G8B8A8_UNORM,
      .extent = {width, height, 1}, .mipLevels = 1, .arrayLayers = 1,
      .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
      .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
   CHECK(vk->CreateImage(device, &image_info, NULL, &image));
   VkMemoryRequirements requirements;
   vk->GetImageMemoryRequirements(device, image, &requirements);
   CHECK(allocate_for(vk, device, heaps, &requirements, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, image, &image_memory));
   CHECK(vk->BindImageMemory(device, image, image_memory, 0));
   bool compressed=nvk_image_from_handle(image)->is_compressed;
   struct nvkmd_mem *allocation=nvk_device_memory_from_handle(image_memory)->mem;
   if (nvk_device_from_handle(device)->nvkmd->pdev->kmd_info.has_compression &&
       (!compressed || !allocation->va || allocation->va->pte_kind!=8)) goto finish;
   fprintf(stderr,"NVK render: compressed-kind=%u implicit-kind=%u extent=%ux%u\n",
      compressed,allocation->va?allocation->va->pte_kind:0,width,height);
   VkImageViewCreateInfo view_info = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image = image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = image_info.format,
      .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
   CHECK(vk->CreateImageView(device, &view_info, NULL, &view));
   VkBufferCreateInfo buffer_info = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = bytes, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
   CHECK(vk->CreateBuffer(device, &buffer_info, NULL, &readback));
   vk->GetBufferMemoryRequirements(device, readback, &requirements);
   CHECK(allocate_for(vk, device, heaps, &requirements,
      VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, VK_NULL_HANDLE, &host_memory));
   CHECK(vk->BindBufferMemory(device, readback, host_memory, 0));
   CHECK(vk->MapMemory(device, host_memory, 0, bytes, 0, &mapped));
   memset(mapped, 0x5a, bytes);
   VkAttachmentDescription attachment = { .format = image_info.format, .samples = VK_SAMPLE_COUNT_1_BIT,
      .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
      .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
      .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED, .finalLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL };
   VkAttachmentReference color = { .attachment = 0, .layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
   VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
      .colorAttachmentCount = 1, .pColorAttachments = &color };
   VkSubpassDependency dependencies[2] = {
      { .srcSubpass = VK_SUBPASS_EXTERNAL, .dstSubpass = 0,
        .srcStageMask = VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
        .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT },
      { .srcSubpass = 0, .dstSubpass = VK_SUBPASS_EXTERNAL,
        .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
        .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT },
   };
   VkRenderPassCreateInfo pass_info = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
      .attachmentCount = 1, .pAttachments = &attachment, .subpassCount = 1, .pSubpasses = &subpass,
      .dependencyCount = 2, .pDependencies = dependencies };
   CHECK(vk->CreateRenderPass(device, &pass_info, NULL, &pass));
   VkFramebufferCreateInfo framebuffer_info = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
      .renderPass = pass, .attachmentCount = 1, .pAttachments = &view, .width = width, .height = height, .layers = 1 };
   CHECK(vk->CreateFramebuffer(device, &framebuffer_info, NULL, &framebuffer));
   VkShaderModuleCreateInfo shader = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
      .codeSize = sizeof(triangle_vert), .pCode = triangle_vert };
   CHECK(vk->CreateShaderModule(device, &shader, NULL, &shaders[0]));
   shader.codeSize = sizeof(triangle_frag); shader.pCode = triangle_frag;
   CHECK(vk->CreateShaderModule(device, &shader, NULL, &shaders[1]));
   VkPushConstantRange constants = { .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT, .size = 16 };
   VkPipelineLayoutCreateInfo layout_info = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
      .pushConstantRangeCount = 1, .pPushConstantRanges = &constants };
   CHECK(vk->CreatePipelineLayout(device, &layout_info, NULL, &layout));
   VkPipelineShaderStageCreateInfo stages[2] = {
      { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = shaders[0], .pName = "main" },
      { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = shaders[1], .pName = "main" },
   };
   VkPipelineVertexInputStateCreateInfo vertices = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
   VkPipelineInputAssemblyStateCreateInfo assembly = { .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
      .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST };
   VkViewport viewport = { .width = width, .height = height, .minDepth = 0, .maxDepth = 1 };
   VkRect2D scissor = { .extent = {width, height} };
   VkPipelineViewportStateCreateInfo viewport_info = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
      .viewportCount = 1, .pViewports = &viewport, .scissorCount = 1, .pScissors = &scissor };
   VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
      .polygonMode = VK_POLYGON_MODE_FILL, .cullMode = VK_CULL_MODE_NONE, .frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE, .lineWidth = 1 };
   VkPipelineMultisampleStateCreateInfo samples = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
      .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
   VkPipelineColorBlendAttachmentState blend_attachment = { .colorWriteMask =
      VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT };
   VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
      .attachmentCount = 1, .pAttachments = &blend_attachment };
   VkGraphicsPipelineCreateInfo pipeline_info = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
      .stageCount = 2, .pStages = stages, .pVertexInputState = &vertices, .pInputAssemblyState = &assembly,
      .pViewportState = &viewport_info, .pRasterizationState = &raster, .pMultisampleState = &samples,
      .pColorBlendState = &blend, .layout = layout, .renderPass = pass };
   fprintf(stderr, "NVK render: graphics pipeline\n");
   CHECK(vk->CreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, &pipeline));
   VkCommandPoolCreateInfo pool_info = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = 0 };
   CHECK(vk->CreateCommandPool(device, &pool_info, NULL, &pool));
   VkCommandBufferAllocateInfo command_info = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
   CHECK(vk->AllocateCommandBuffers(device, &command_info, &cmd));
   VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
   CHECK(vk->BeginCommandBuffer(cmd, &begin));
   VkClearValue clear = { .color = { .float32 = {0, 0, 0, 1} } };
   VkRenderPassBeginInfo render = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
      .renderPass = pass, .framebuffer = framebuffer, .renderArea = scissor, .clearValueCount = 1, .pClearValues = &clear };
   vk->CmdBeginRenderPass(cmd, &render, VK_SUBPASS_CONTENTS_INLINE);
   vk->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
   const float rgba[4] = { generation == 0 ? 1 : 0, generation == 0 ? 0 : 1, 0, 1 };
   vk->CmdPushConstants(cmd, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(rgba), rgba);
   vk->CmdDraw(cmd, 3, 1, 0, 0);
   vk->CmdEndRenderPass(cmd);
   VkBufferImageCopy region = { .bufferRowLength = pitch / 4, .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .imageExtent = {width, height, 1} };
   vk->CmdCopyImageToBuffer(cmd, image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, display ? target.buffer : readback, 1, &region);
   VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
      .dstAccessMask = display ? VK_ACCESS_MEMORY_READ_BIT : VK_ACCESS_HOST_READ_BIT };
   vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, display ? VK_PIPELINE_STAGE_ALL_COMMANDS_BIT : VK_PIPELINE_STAGE_HOST_BIT, 0, 1, &barrier, 0, NULL, 0, NULL);
   CHECK(vk->EndCommandBuffer(cmd));
   VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
   CHECK(vk->CreateFence(device, &fence_info, NULL, &fence));
   VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd };
   fprintf(stderr, "NVK render: submit\n");
   CHECK(vk->QueueSubmit(queue, 1, &submit, fence));
   CHECK(vk->WaitForFences(device, 1, &fence, VK_TRUE, UINT64_C(2000000000)));
   fprintf(stderr, "NVK render: GPU completed display=%u\n", display);
   if (display) {
      // Normal presentation ends here: optimal image -> display-owned VRAM,
      // completion -> UPDATE. No host access to pixel data is involved.
      CHECK(aluminos_nvk_present(device, &target, &stamp));
      fprintf(stderr, "NVK render: presented stamp=%llu\n", (unsigned long long)stamp);
      if (!stamp) goto finish;
      // Independent diagnostic readback AFTER the hardware presentation. Read
      // the actual scanout buffer, not the original render image.
      fprintf(stderr, "NVK render: reset for readback\n");
      CHECK(vk->ResetCommandBuffer(cmd, 0));
      CHECK(vk->ResetFences(device, 1, &fence));
      CHECK(vk->BeginCommandBuffer(cmd, &begin));
      barrier.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
      vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
         0, 1, &barrier, 0, NULL, 0, NULL);
      VkBufferCopy copy = { .size = bytes };
      vk->CmdCopyBuffer(cmd, target.buffer, readback, 1, &copy);
      barrier.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
      vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
         0, 1, &barrier, 0, NULL, 0, NULL);
      CHECK(vk->EndCommandBuffer(cmd));
      fprintf(stderr, "NVK render: readback submit\n");
      CHECK(vk->QueueSubmit(queue, 1, &submit, fence));
      CHECK(vk->WaitForFences(device, 1, &fence, VK_TRUE, UINT64_C(2000000000)));
   }
   ok = true;
   for (uint32_t y = 0; y < height && ok; y++) for (uint32_t x = 0; x < width; x++) {
      // Exact eighth-pixel coordinates, including non-multiple-of-eight
      // monitor extents. Top and left edges are inclusive; right is exclusive.
      int64_t px = 8 * x + 4, py = 8 * y + 4;
      int64_t ax = width, bx = 7 * width, cx = 4 * width, ay = height, cy = 7 * height;
      bool inside = py >= ay && (cx - bx) * (py - ay) - (cy - ay) * (px - bx) > 0 &&
                    (ax - cx) * (py - cy) - (ay - cy) * (px - cx) >= 0;
      uint8_t expected[4] = { inside && generation == 0 ? 255 : 0, inside && generation != 0 ? 255 : 0, 0, 255 };
      if (display) { uint8_t r = expected[0]; expected[0] = expected[2]; expected[2] = r; }
      const volatile uint8_t *pixel = (volatile uint8_t *)mapped + (uint64_t)y * pitch + x * 4;
      for (unsigned c = 0; c < 4; c++) if (pixel[c] != expected[c]) {
         fprintf(stderr, "NVK render mismatch x=%u y=%u channel=%u expected=%u observed=%u\n", x, y, c, expected[c], pixel[c]);
         ok = false; break;
      }
      if (!ok) break;
   }
finish:
   if (fence) vk->DestroyFence(device, fence, NULL);
   if (pool) vk->DestroyCommandPool(device, pool, NULL);
   if (pipeline) vk->DestroyPipeline(device, pipeline, NULL);
   if (layout) vk->DestroyPipelineLayout(device, layout, NULL);
   for (unsigned i = 0; i < 2; i++) if (shaders[i]) vk->DestroyShaderModule(device, shaders[i], NULL);
   if (framebuffer) vk->DestroyFramebuffer(device, framebuffer, NULL);
   if (pass) vk->DestroyRenderPass(device, pass, NULL);
   if (view) vk->DestroyImageView(device, view, NULL);
   if (image) vk->DestroyImage(device, image, NULL);
   if (image_memory) vk->FreeMemory(device, image_memory, NULL);
   if (mapped) vk->UnmapMemory(device, host_memory);
   if (readback) vk->DestroyBuffer(device, readback, NULL);
   if (host_memory) vk->FreeMemory(device, host_memory, NULL);
   aluminos_nvk_present_release(device, &target);
   if (display && output)
      fprintf(stderr, "AluminOS: MESA Vulkan output=%u generation=%u extent=%ux%u pitch=%u pixels=%u stamp=%llu cpu-copy=0 verified=%u\n",
              output, generation, width, height, pitch, width * height, (unsigned long long)stamp, ok);
   else if (display)
      fprintf(stderr, "AluminOS: MESA Vulkan present generation=%u extent=%ux%u pitch=%u pixels=%u stamp=%llu cpu-copy=0 verified=%u\n",
              generation, width, height, pitch, width * height, (unsigned long long)stamp, ok);
   else fprintf(stderr, "AluminOS: MESA Vulkan render generation=%u extent=%ux%u pixels=%u verified=%u\n", generation, width, height, width * height, ok);
   return ok;
#undef CHECK
}

bool aluminos_nvk_render_qualification(VkDevice device, VkQueue queue,
                                      const VkPhysicalDeviceMemoryProperties *heaps, unsigned generation)
{
   uint32_t count = 0;
   if (aluminos_nvk_output_count(nvk_device_from_handle(device)->nvkmd, &count) != VK_SUCCESS || !count || count > 4) return false;
   if (!render_qualification(device, queue, heaps, generation, false, 0)) return false;
   for (uint32_t output = 0; output < count; output++)
      if (!render_qualification(device, queue, heaps, generation, true, output)) return false;
   fprintf(stderr, "AluminOS: MESA Vulkan outputs=%u generation=%u readback=each-scanout verified=1\n", count, generation);
   return true;
}
