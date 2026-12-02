/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define VK_IMAGE_USAGE_TRANSFER_SRC_BIT 1
#define VK_IMAGE_LAYOUT_PRESENT_SRC_KHR 2
#define VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL 3
#define VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER 4
#define VK_ACCESS_MEMORY_WRITE_BIT 8
#define VK_ACCESS_TRANSFER_READ_BIT 16
#define VK_ACCESS_MEMORY_READ_BIT 32
#define VK_QUEUE_FAMILY_IGNORED UINT32_MAX
#define VK_IMAGE_ASPECT_COLOR_BIT 64
#define VK_PIPELINE_STAGE_ALL_COMMANDS_BIT 128
#define VK_PIPELINE_STAGE_TRANSFER_BIT 256
#define VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT 512
typedef int VkImage;
typedef int VkBuffer;
typedef struct {uint32_t aspectMask,baseMipLevel,levelCount,baseArrayLayer,layerCount;} Range;
typedef struct {uint32_t aspectMask,mipLevel,baseArrayLayer,layerCount;} Layers;
typedef struct {uint32_t width,height,depth;} Extent;
typedef struct {int sType;unsigned srcAccessMask,dstAccessMask;int oldLayout,newLayout;
   uint32_t srcQueueFamilyIndex,dstQueueFamilyIndex;VkImage image;Range subresourceRange;} VkImageMemoryBarrier;
typedef struct {uint32_t bufferRowLength;Layers imageSubresource;Extent imageExtent;} VkBufferImageCopy;
struct vk_image {int format;unsigned usage;};
struct nvk_image {struct vk_image vk;};
static struct nvk_image image = {{.format=7,.usage=VK_IMAGE_USAGE_TRANSFER_SRC_BIT}};
static struct nvk_image *nvk_image_from_handle(VkImage handle)
{ assert(handle == 11); return &image; }
struct aluminos_nvk_texture {VkImage image;unsigned width,height;};
struct aluminos_nvk_surface {bool present_image, direct_only; uint32_t direct_output;struct aluminos_nvk_texture texture;};
struct aluminos_nvk_scene_draw {struct aluminos_nvk_surface *surface;
   unsigned x,y,width,height,source_x,source_y;float color[4];uint64_t layer;uint32_t opacity;};
struct aluminos_nvk_target {unsigned width,height;};
struct aluminos_nvk_scanout {struct {int format;unsigned pitch;} info;VkBuffer buffer;};
struct aluminos_nvk_scene {int cmd,timestamps;unsigned current_output;
   struct aluminos_nvk_target target;struct aluminos_nvk_scanout scanout;};
static struct aluminos_nvk_target *target(struct aluminos_nvk_scene *s) {return &s->target;}
static struct aluminos_nvk_scanout *output_scanout(struct aluminos_nvk_scene *s,uint32_t index)
{assert(index == s->current_output);return &s->scanout;}
enum {BEFORE=1,STAMP=2,COPY=3,AFTER=4};
static int calls[4];static unsigned call_count;static bool expect_stamp=true;
static void barrier(int cmd,unsigned source,unsigned destination,unsigned flags,unsigned mcount,
   const void *mem,unsigned bcount,const void *buf,unsigned icount,const VkImageMemoryBarrier *b)
{assert(cmd == 5 && flags == 0 && mcount == 0 && !mem && bcount == 0 && !buf && icount == 1);
 assert(call_count < 4 && b->image == 11 && b->srcQueueFamilyIndex == VK_QUEUE_FAMILY_IGNORED && b->dstQueueFamilyIndex == VK_QUEUE_FAMILY_IGNORED);
 assert(b->subresourceRange.aspectMask == VK_IMAGE_ASPECT_COLOR_BIT && b->subresourceRange.levelCount == 1 && b->subresourceRange.layerCount == 1);
 if (call_count == 0) {assert(source == VK_PIPELINE_STAGE_ALL_COMMANDS_BIT && destination == VK_PIPELINE_STAGE_TRANSFER_BIT);
    assert(b->oldLayout == VK_IMAGE_LAYOUT_PRESENT_SRC_KHR && b->newLayout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    assert(b->srcAccessMask == VK_ACCESS_MEMORY_WRITE_BIT && b->dstAccessMask == VK_ACCESS_TRANSFER_READ_BIT);calls[call_count++] = BEFORE;}
 else {assert(call_count == (expect_stamp ? 3u : 2u) && source == VK_PIPELINE_STAGE_TRANSFER_BIT && destination == VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    assert(b->oldLayout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL && b->newLayout == VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);
    assert(b->srcAccessMask == VK_ACCESS_TRANSFER_READ_BIT && b->dstAccessMask == VK_ACCESS_MEMORY_READ_BIT);calls[call_count++] = AFTER;}}
static void timestamp(int cmd,unsigned stage,int query,unsigned index)
{assert(cmd == 5 && stage == VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT && query == 6 && index == 1);
 assert(call_count == 1);calls[call_count++] = STAMP;}
static void copy(int cmd,VkImage src,int layout,VkBuffer dst,unsigned count,const VkBufferImageCopy *region)
{assert(cmd == 5 && src == 11 && layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL && dst == 12 && count == 1);
 assert(call_count == (expect_stamp ? 2u : 1u) && region->bufferRowLength == 128 && region->imageSubresource.aspectMask == VK_IMAGE_ASPECT_COLOR_BIT);
 assert(region->imageSubresource.layerCount == 1 && region->imageExtent.width == 100 && region->imageExtent.height == 50 && region->imageExtent.depth == 1);
 calls[call_count++] = COPY;}
static struct {void (*CmdPipelineBarrier)(int,unsigned,unsigned,unsigned,unsigned,const void *,unsigned,const void *,unsigned,const VkImageMemoryBarrier *);
   void (*CmdWriteTimestamp)(int,unsigned,int,unsigned);
   void (*CmdCopyImageToBuffer)(int,VkImage,int,VkBuffer,unsigned,const VkBufferImageCopy *);} vk={barrier,timestamp,copy};
#define VK(s) (&vk)

/* PRODUCTION */

int main(void)
{
   struct aluminos_nvk_scene s={.cmd=5,.timestamps=6,.target={100,50},.scanout={.info={7,512},.buffer=12}};
   struct aluminos_nvk_surface surface={.present_image=true,.texture={11,100,50}};
   struct aluminos_nvk_scene_draw d={.surface=&surface,.width=100,.height=50,.color={1,1,1,1}};
   assert(record_direct_present_copy(&s,&d,1));
   assert(call_count == 4 && calls[0] == BEFORE && calls[1] == STAMP && calls[2] == COPY && calls[3] == AFTER);
   call_count=0;s.timestamps=0;expect_stamp=false;
   assert(record_direct_present_copy(&s,&d,1));
   assert(call_count == 3 && calls[0] == BEFORE && calls[1] == COPY && calls[2] == AFTER);
   call_count=0;
   image.vk.format=8;assert(!record_direct_present_copy(&s,&d,1) && !call_count);image.vk.format=7;
   image.vk.usage=0;assert(!record_direct_present_copy(&s,&d,1) && !call_count);image.vk.usage=VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
   d.width=99;assert(!record_direct_present_copy(&s,&d,1) && !call_count);d.width=100;
   d.source_x=1;assert(!record_direct_present_copy(&s,&d,1) && !call_count);d.source_x=0;
   d.color[3]=0.5f;assert(!record_direct_present_copy(&s,&d,1) && !call_count);d.color[3]=1;
   assert(!record_direct_present_copy(&s,&d,0) && !call_count);
   assert(!record_direct_present_copy(&s,&d,2) && !call_count);
   surface.direct_only=true;surface.direct_output=1;
   assert(!direct_present_eligible(&s,&d,1) && !call_count);
   assert(!record_direct_present_copy(&s,&d,1) && !call_count);
   surface.direct_output=0;
   assert(direct_present_eligible(&s,&d,1));
   return 0;
}
