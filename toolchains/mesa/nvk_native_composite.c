/* SPDX-License-Identifier: MIT */
#include "nvk_native_composite.h"
#include "vk_device.h"
#include "nvk_native_triangle.h"
#include <string.h>
#include <stdlib.h>

struct aluminos_group_surface {
   struct aluminos_nvk_target target;
   VkDescriptorSet set;
   struct aluminos_group_surface *next;
};

static void release_groups(VkDevice device, struct aluminos_nvk_compositor *c,
                           struct aluminos_group_surface **head)
{
   while (*head) {
      struct aluminos_group_surface *group = *head;
      *head = group->next;
      if (group->set) aluminos_nvk_compositor_unbind(device, c, group->set);
      aluminos_nvk_target_destroy(device, &group->target);
      free(group);
   }
}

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


void aluminos_nvk_target_destroy(VkDevice device, struct aluminos_nvk_target *t)
{
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   if (t->framebuffer) vk->DestroyFramebuffer(device,t->framebuffer,NULL);
   if (t->view) vk->DestroyImageView(device,t->view,NULL);
   if (t->image) vk->DestroyImage(device,t->image,NULL);
   if (t->image_memory) vk->FreeMemory(device,t->image_memory,NULL);
   memset(t,0,sizeof(*t));
}
VkResult aluminos_nvk_target_create(VkDevice device, const VkPhysicalDeviceMemoryProperties *heaps,
   const struct aluminos_nvk_compositor *c, uint32_t width, uint32_t height, struct aluminos_nvk_target *out)
{
   if (!width || !height || width > 8192 || height > 8192 || !c->pass) return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   struct aluminos_nvk_target t = {.width=width,.height=height};
   VkFormat format=c->format;VkResult result;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) goto fail; } while (0)
   VkImageCreateInfo image_info = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType = VK_IMAGE_TYPE_2D, .format = format,
      .extent = {width, height, 1}, .mipLevels = 1, .arrayLayers = 1,
      .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
      .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
   CHECK(vk->CreateImage(device, &image_info, NULL, &t.image));
   VkMemoryRequirements requirements;
   vk->GetImageMemoryRequirements(device, t.image, &requirements);
   CHECK(allocate_for(vk, device, heaps, &requirements, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, t.image, &t.image_memory));
   CHECK(vk->BindImageMemory(device, t.image, t.image_memory, 0));
   VkImageViewCreateInfo view_info = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image = t.image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = image_info.format,
      .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
   CHECK(vk->CreateImageView(device, &view_info, NULL, &t.view));
   VkFramebufferCreateInfo framebuffer_info = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
      .renderPass = c->pass, .attachmentCount = 1, .pAttachments = &t.view, .width = width, .height = height, .layers = 1 };
   CHECK(vk->CreateFramebuffer(device, &framebuffer_info, NULL, &t.framebuffer));
   *out=t;return VK_SUCCESS;
fail:
   aluminos_nvk_target_destroy(device,&t);return result;
#undef CHECK
}

void aluminos_nvk_compositor_destroy(VkDevice device, struct aluminos_nvk_compositor *c)
{
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   release_groups(device, c, &c->groups);
   if (c->descriptors) vk->DestroyDescriptorPool(device, c->descriptors, NULL);
   for (unsigned i = 0; i < 2; i++) if (c->pipelines[i]) vk->DestroyPipeline(device, c->pipelines[i], NULL);
   if (c->layout) vk->DestroyPipelineLayout(device, c->layout, NULL);
   if (c->set_layout) vk->DestroyDescriptorSetLayout(device, c->set_layout, NULL);
   for (unsigned i = 0; i < 3; i++) if (c->shaders[i]) vk->DestroyShaderModule(device, c->shaders[i], NULL);
   aluminos_nvk_target_destroy(device, &c->target);
   if (c->pass) vk->DestroyRenderPass(device, c->pass, NULL);
   memset(c, 0, sizeof(*c));
}

VkResult aluminos_nvk_compositor_create(VkDevice device, const VkPhysicalDeviceMemoryProperties *heaps,
   uint32_t width, uint32_t height, VkFormat format, uint32_t textures, struct aluminos_nvk_compositor *out)
{
   if (!width || !height || width > 8192 || height > 8192 || !textures ||
       (format != VK_FORMAT_R8G8B8A8_UNORM && format != VK_FORMAT_B8G8R8A8_UNORM)) return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   struct aluminos_nvk_compositor c = { .format = format };
   VkResult result;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) goto fail; } while (0)
   VkDescriptorSetLayoutBinding binding = { .binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
      .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT };
   VkDescriptorSetLayoutCreateInfo set_info = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
      .bindingCount = 1, .pBindings = &binding };
   CHECK(vk->CreateDescriptorSetLayout(device, &set_info, NULL, &c.set_layout));
   VkDescriptorPoolSize size = { .type = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .descriptorCount = textures };
   VkDescriptorPoolCreateInfo pool = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
      .flags = VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT, .maxSets = textures, .poolSizeCount = 1, .pPoolSizes = &size };
   CHECK(vk->CreateDescriptorPool(device, &pool, NULL, &c.descriptors));
   VkAttachmentDescription attachment = { .format = format, .samples = VK_SAMPLE_COUNT_1_BIT,
      .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
      .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
      .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED, .finalLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL };
   VkAttachmentReference color = { .attachment = 0, .layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
   VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
      .colorAttachmentCount = 1, .pColorAttachments = &color };
   VkSubpassDependency dependencies[2] = {
      { .srcSubpass = VK_SUBPASS_EXTERNAL, .dstSubpass = 0,
        .srcStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT, .srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT, .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
        .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT },
      { .srcSubpass = 0, .dstSubpass = VK_SUBPASS_EXTERNAL,
        .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
        .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT },
   };
   VkRenderPassCreateInfo pass_info = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
      .attachmentCount = 1, .pAttachments = &attachment, .subpassCount = 1, .pSubpasses = &subpass,
      .dependencyCount = 2, .pDependencies = dependencies };
   CHECK(vk->CreateRenderPass(device, &pass_info, NULL, &c.pass));
   CHECK(aluminos_nvk_target_create(device, heaps, &c, width, height, &c.target));
   VkShaderModuleCreateInfo shader = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
      .codeSize = sizeof(composite_vert), .pCode = composite_vert };
   CHECK(vk->CreateShaderModule(device, &shader, NULL, &c.shaders[0]));
   shader.codeSize = sizeof(composite_frag); shader.pCode = composite_frag;
   CHECK(vk->CreateShaderModule(device, &shader, NULL, &c.shaders[1]));
   shader.codeSize = sizeof(solid_frag); shader.pCode = solid_frag;
   CHECK(vk->CreateShaderModule(device, &shader, NULL, &c.shaders[2]));
   VkPushConstantRange constants = { .stageFlags = VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, .size = 48 };
   VkPipelineLayoutCreateInfo layout_info = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
      .setLayoutCount = 1, .pSetLayouts = &c.set_layout, .pushConstantRangeCount = 1, .pPushConstantRanges = &constants };
   CHECK(vk->CreatePipelineLayout(device, &layout_info, NULL, &c.layout));
   VkPipelineShaderStageCreateInfo stages[2] = {
      { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = c.shaders[0], .pName = "main" },
      { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = c.shaders[1], .pName = "main" },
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
   VkPipelineColorBlendAttachmentState blend_attachment = {
      .blendEnable = VK_TRUE, .srcColorBlendFactor = VK_BLEND_FACTOR_ONE,
      .dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA, .colorBlendOp = VK_BLEND_OP_ADD,
      .srcAlphaBlendFactor = VK_BLEND_FACTOR_ONE, .dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
      .alphaBlendOp = VK_BLEND_OP_ADD, .colorWriteMask =
      VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT };
   VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
      .attachmentCount = 1, .pAttachments = &blend_attachment };
   const VkDynamicState states[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
   VkPipelineDynamicStateCreateInfo dynamic = {.sType=VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
      .dynamicStateCount=2,.pDynamicStates=states};
   VkGraphicsPipelineCreateInfo pipeline_info = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
      .stageCount = 2, .pStages = stages, .pVertexInputState = &vertices, .pInputAssemblyState = &assembly,
      .pViewportState = &viewport_info, .pRasterizationState = &raster, .pMultisampleState = &samples,
      .pColorBlendState = &blend, .pDynamicState=&dynamic, .layout = c.layout, .renderPass = c.pass };
   CHECK(vk->CreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, &c.pipelines[0]));
   stages[1].module = c.shaders[2];
   CHECK(vk->CreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline_info, NULL, &c.pipelines[1]));
   *out = c;
   return VK_SUCCESS;
fail:
   aluminos_nvk_compositor_destroy(device, &c);
   return result;
#undef CHECK
}

VkResult aluminos_nvk_compositor_bind(VkDevice device, struct aluminos_nvk_compositor *c,
   const struct aluminos_nvk_texture *texture, VkDescriptorSet *out)
{
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   VkDescriptorSetAllocateInfo info = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
      .descriptorPool = c->descriptors, .descriptorSetCount = 1, .pSetLayouts = &c->set_layout };
   VkDescriptorSet set;
   VkResult result = vk->AllocateDescriptorSets(device, &info, &set);
   if (result != VK_SUCCESS) return result;
   VkDescriptorImageInfo image = { .imageView = texture->view, .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
   VkWriteDescriptorSet write = { .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
      .dstSet = set, .dstBinding = 0, .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, .pImageInfo = &image };
   vk->UpdateDescriptorSets(device, 1, &write, 0, NULL);
   *out = set;
   return VK_SUCCESS;
}

VkResult aluminos_nvk_compositor_unbind(VkDevice device, struct aluminos_nvk_compositor *c, VkDescriptorSet set)
{
   return vk_device_from_handle(device)->dispatch_table.FreeDescriptorSets(device, c->descriptors, 1, &set);
}

VkResult aluminos_nvk_compositor_record(VkDevice device, VkCommandBuffer cmd,
   const struct aluminos_nvk_compositor *c, const struct aluminos_nvk_draw *draws, uint32_t count)
{
   return aluminos_nvk_compositor_record_target(device,cmd,c,&c->target,draws,count);
}
VkResult aluminos_nvk_compositor_record_target(VkDevice device, VkCommandBuffer cmd,
   const struct aluminos_nvk_compositor *c, const struct aluminos_nvk_target *t,
   const struct aluminos_nvk_draw *draws, uint32_t count)
{
   return aluminos_nvk_compositor_record_rows(device,cmd,c,t,draws,count,0,t->height);
}

/* The attachment is transient between passes. Only these rows are copied
 * out afterwards. The scanout slot retains every row outside the copy. */
VkResult aluminos_nvk_compositor_record_rows(VkDevice device, VkCommandBuffer cmd,
   const struct aluminos_nvk_compositor *c, const struct aluminos_nvk_target *t,
   const struct aluminos_nvk_draw *draws, uint32_t count, uint32_t first, uint32_t end)
{
   if (first >= end || end > t->height) return VK_ERROR_INITIALIZATION_FAILED;
   if (count && !draws) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++) {
      const struct aluminos_nvk_draw *d = &draws[i];
      if (!d->width || !d->height || d->x >= t->width || d->y >= t->height ||
          d->width > t->width - d->x || d->height > t->height - d->y) return VK_ERROR_UNKNOWN;
      if (d->texture) {
         if (d->source_width > 8192 || d->source_height > 8192 || d->source_x >= d->source_width || d->source_y >= d->source_height ||
             d->width > d->source_width - d->source_x || d->height > d->source_height - d->source_y)
            return VK_ERROR_UNKNOWN;
      } else {
         if (!(d->color[3] >= 0 && d->color[3] <= 1)) return VK_ERROR_UNKNOWN;
         for (unsigned k = 0; k < 3; k++) if (!(d->color[k] >= 0 && d->color[k] <= d->color[3])) return VK_ERROR_UNKNOWN;
      }
   }
   struct vk_device_dispatch_table *vk = &vk_device_from_handle(device)->dispatch_table;
   VkClearValue clear = { .color = { .float32 = {0, 0, 0, 0} } };
   VkRect2D area={.offset={0,(int32_t)first},.extent={t->width,end-first}};
   VkRenderPassBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
      .renderPass = c->pass, .framebuffer = t->framebuffer, .renderArea = area,
      .clearValueCount = 1, .pClearValues = &clear };
   vk->CmdBeginRenderPass(cmd, &begin, VK_SUBPASS_CONTENTS_INLINE);
   VkViewport viewport={.width=t->width,.height=t->height,.minDepth=0,.maxDepth=1};
   vk->CmdSetViewport(cmd,0,1,&viewport);vk->CmdSetScissor(cmd,0,1,&area);
   for (uint32_t i = 0; i < count; i++) {
      const struct aluminos_nvk_draw *d = &draws[i];
      if (d->y >= end || d->y+d->height <= first) continue;
      struct { float rect[4]; int32_t offset[4]; float color[4]; } push = {
         .rect = {2.0f * d->x / t->width - 1, 2.0f * d->y / t->height - 1,
                  2.0f * d->width / t->width, 2.0f * d->height / t->height},
         .offset = {(int32_t)d->source_x - (int32_t)d->x, (int32_t)d->source_y - (int32_t)d->y, 0, 0} };
      memcpy(push.color, d->color, sizeof(push.color));
      if (d->texture) push.color[3] = d->flattened ? d->opacity / 255.0f : 1.0f;
      vk->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, c->pipelines[d->texture ? 0 : 1]);
      if (d->texture) vk->CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, c->layout, 0, 1, &d->texture, 0, NULL);
      vk->CmdPushConstants(cmd, c->layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(push), &push);
      vk->CmdDraw(cmd, 6, 1, 0, 0);
   }
   vk->CmdEndRenderPass(cmd);
   return VK_SUCCESS;
}

// Both session owners have retired the previous command buffer before recording.
// Each isolated root retains one sampled color attachment until that fence.
VkResult aluminos_nvk_compositor_record_groups(VkDevice device, VkCommandBuffer cmd,
   const VkPhysicalDeviceMemoryProperties *heaps, struct aluminos_nvk_compositor *c,
   const struct aluminos_nvk_target *target, struct aluminos_nvk_draw *draws,
   uint32_t count, uint32_t first, uint32_t end)
{
   struct aluminos_group_surface **next = &c->groups;
   uint32_t written = 0;
   for (uint32_t i = 0; i < count;) {
      if (!draws[i].layer) {
         draws[written++] = draws[i++];
         continue;
      }
      uint32_t start = i, left = target->width, top = target->height, right = 0, bottom = 0;
      const uint64_t layer = draws[i].layer;
      const uint32_t opacity = draws[i].opacity;
      while (i < count && draws[i].layer == layer) {
         struct aluminos_nvk_draw *d = &draws[i++];
         if (d->opacity != opacity || opacity > 255 || !d->width || !d->height ||
             d->x >= target->width || d->y >= target->height ||
             d->width > target->width - d->x || d->height > target->height - d->y)
            return VK_ERROR_INITIALIZATION_FAILED;
         if (left > d->x) left = d->x;
         if (top > d->y) top = d->y;
         if (right < d->x + d->width) right = d->x + d->width;
         if (bottom < d->y + d->height) bottom = d->y + d->height;
      }
      if (top >= end || bottom <= first || !opacity) continue;
      uint32_t width = right - left, height = bottom - top;
      struct aluminos_group_surface *group = *next;
      if (group && (group->target.width != width || group->target.height != height)) {
         release_groups(device, c, next);
         group = NULL;
      }
      if (!group) {
         *next = group = calloc(1, sizeof(*group));
         if (!group) return VK_ERROR_OUT_OF_HOST_MEMORY;
         VkResult status = aluminos_nvk_target_create(device, heaps, c, width, height, &group->target);
         if (status == VK_SUCCESS) {
            struct aluminos_nvk_texture view = {.view = group->target.view};
            status = aluminos_nvk_compositor_bind(device, c, &view, &group->set);
         }
         if (status != VK_SUCCESS) {
            release_groups(device, c, next);
            return status;
         }
      }
      next = &group->next;
      for (uint32_t j = start; j < i; j++) {
         draws[j].x -= left;
         draws[j].y -= top;
      }
      VkResult status = aluminos_nvk_compositor_record_rows(device, cmd, c, &group->target,
         &draws[start], i-start, 0, height);
      if (status != VK_SUCCESS) return status;
      VkImageMemoryBarrier barrier = {.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .srcAccessMask=VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .dstAccessMask=VK_ACCESS_SHADER_READ_BIT,
         .oldLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, .newLayout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
         .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
         .image=group->target.image, .subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
      vk_device_from_handle(device)->dispatch_table.CmdPipelineBarrier(cmd,
         VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
         0, 0, NULL, 0, NULL, 1, &barrier);
      draws[written++] = (struct aluminos_nvk_draw){.x=left,.y=top,.width=width,.height=height,
         .source_width=width,.source_height=height,.texture=group->set,.flattened=true,.opacity=opacity};
   }
   release_groups(device, c, next);
   return aluminos_nvk_compositor_record_rows(device, cmd, c, target, draws, written, first, end);
}
