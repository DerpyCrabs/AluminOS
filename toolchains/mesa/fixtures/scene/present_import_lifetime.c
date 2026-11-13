/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef int VkResult;
typedef int VkDevice;
typedef int VkImage;
typedef int VkImageView;
typedef int VkDescriptorSet;
#define VK_SUCCESS 0
#define VK_ERROR_UNKNOWN -1
#define VK_ERROR_DEVICE_LOST -2
#define VK_ERROR_INITIALIZATION_FAILED -3
#define VK_ERROR_OUT_OF_HOST_MEMORY -4
#define VK_ERROR_FORMAT_NOT_SUPPORTED -5
#define VK_IMAGE_TYPE_2D 2
#define VK_SAMPLE_COUNT_1_BIT 1
#define VK_IMAGE_USAGE_SAMPLED_BIT 1
#define VK_IMAGE_USAGE_TRANSFER_SRC_BIT 2
#define VK_FORMAT_R8G8B8A8_UNORM 3
#define VK_FORMAT_B8G8R8A8_UNORM 4
#define VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL 5
#define VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO 6
#define VK_IMAGE_VIEW_TYPE_2D 7
#define VK_IMAGE_ASPECT_COLOR_BIT 8
typedef struct {uint32_t aspectMask,baseMipLevel,levelCount,baseArrayLayer,layerCount;} Range;
typedef struct {int sType;VkImage image;int viewType,format;Range subresourceRange;} VkImageViewCreateInfo;
struct vk_device {int unused;};
struct vk_image {struct {struct vk_device *device;} base;int image_type,samples;
   unsigned array_layers,mip_levels,usage;int format;struct {unsigned width,height;} extent;};
struct nvk_image {struct vk_image vk;};
static struct vk_device native_device;
static struct nvk_image native_image={.vk={.base={&native_device},.image_type=VK_IMAGE_TYPE_2D,
   .samples=VK_SAMPLE_COUNT_1_BIT,.array_layers=1,.mip_levels=1,
   .usage=VK_IMAGE_USAGE_SAMPLED_BIT|VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
   .format=VK_FORMAT_B8G8R8A8_UNORM,.extent={100,50}}};
static struct nvk_image *nvk_image_from_handle(VkImage image)
{assert(image == 11);return &native_image;}
static unsigned view_creates,view_destroys,binds,unbinds;
static VkResult create_view(VkDevice device,const VkImageViewCreateInfo *info,const void *allocator,VkImageView *view)
{assert(device == 1 && !allocator && info->image == 11 && info->viewType == VK_IMAGE_VIEW_TYPE_2D);
 view_creates++;*view=21;return VK_SUCCESS;}
static void destroy_view(VkDevice device,VkImageView view,const void *allocator)
{assert(device == 1 && view == 21 && !allocator);view_destroys++;}
struct nvk_device {struct vk_device vk;struct {VkResult (*CreateImageView)(VkDevice,const VkImageViewCreateInfo *,const void *,VkImageView *);
   void (*DestroyImageView)(VkDevice,VkImageView,const void *);} dispatch;};
static struct nvk_device fake_device={.dispatch={create_view,destroy_view}};
static struct nvk_device *nvk_device_from_handle(VkDevice device)
{assert(device == 1);return &fake_device;}
#define VK(s) (&nvk_device_from_handle((s)->device)->dispatch)
struct aluminos_nvk_texture {VkImage image;VkImageView view;unsigned width,height;int layout;};
struct aluminos_nvk_target {unsigned width,height;};
struct aluminos_nvk_compositor {int format;struct aluminos_nvk_target target;};
struct scene_output {struct aluminos_nvk_target target;};
struct aluminos_nvk_surface {struct aluminos_nvk_surface *next;struct aluminos_nvk_texture texture;
   void *damage;VkDescriptorSet set;void *external_owner;void (*external_release)(void *);
   bool present_image,direct_only,transitioned,uploaded;uint32_t direct_output;};
struct aluminos_nvk_scene {VkDevice device;struct aluminos_nvk_compositor compositor;
   struct scene_output outputs[2];unsigned output_count;struct aluminos_nvk_surface *surfaces;
   bool failed,recording,pending;};
static VkResult aluminos_nvk_compositor_bind(VkDevice device,struct aluminos_nvk_compositor *compositor,
   struct aluminos_nvk_texture *texture,VkDescriptorSet *set)
{assert(device == 1 && compositor && texture->view == 21);binds++;*set=31;return VK_SUCCESS;}
static VkResult aluminos_nvk_compositor_unbind(VkDevice device,struct aluminos_nvk_compositor *compositor,VkDescriptorSet set)
{assert(device == 1 && compositor && set == 31);unbinds++;return VK_SUCCESS;}
static void aluminos_nvk_texture_destroy(VkDevice device,struct aluminos_nvk_texture *texture)
{(void)device;(void)texture;assert(0 && "present imports must not own images");}

/* PRODUCTION */

int main(void)
{
   struct aluminos_nvk_scene s={.device=1,.compositor={.format=VK_FORMAT_B8G8R8A8_UNORM,.target={100,50}},
      .outputs={{{100,50}},{{80,50}}},.output_count=2};
   /* Keep the stub's device pointer identical to the image owner. */
   native_image.vk.base.device=&fake_device.vk;
   struct aluminos_nvk_surface *p=NULL;
   assert(aluminos_nvk_scene_import_present(&s,11,0,&p)==VK_SUCCESS);
   assert(p && p->direct_only && p->direct_output==0 && !p->texture.view && !p->set);
   assert(!view_creates && !binds);
   assert(aluminos_nvk_scene_release(&s,p)==VK_SUCCESS);
   assert(!view_destroys && !unbinds && !s.surfaces);
   native_image.vk.format=VK_FORMAT_R8G8B8A8_UNORM;
   assert(aluminos_nvk_scene_import_present(&s,11,0,&p)==VK_SUCCESS);
   assert(p && !p->direct_only && p->texture.view==21 && p->set==31);
   assert(view_creates==1 && binds==1);
   assert(aluminos_nvk_scene_release(&s,p)==VK_SUCCESS);
   assert(view_destroys==1 && unbinds==1 && !s.surfaces);
   native_image.vk.format=VK_FORMAT_B8G8R8A8_UNORM;
   assert(aluminos_nvk_scene_import_present(&s,11,1,&p)==VK_SUCCESS);
   assert(p && !p->direct_only && p->direct_output==1);
   assert(aluminos_nvk_scene_release(&s,p)==VK_SUCCESS);
   assert(view_creates==2 && binds==2 && view_destroys==2 && unbinds==2);
   assert(aluminos_nvk_scene_import_present(&s,11,2,&p)==VK_ERROR_INITIALIZATION_FAILED && !p);
   assert(view_creates==2 && binds==2);
   return 0;
}
