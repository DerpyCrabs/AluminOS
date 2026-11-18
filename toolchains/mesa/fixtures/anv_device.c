/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native_device.h"
#include <assert.h>
#include <math.h>
static enum anv_native_status response;
static unsigned claims,releases,losses;
static struct aluminos_anv_owner *const owner=(void *)1;
enum anv_native_status aluminos_anv_owner_device_claim(struct aluminos_anv_owner *o)
{assert(o==owner);claims++;return response;}
enum anv_native_status aluminos_anv_owner_device_unclaim(struct aluminos_anv_owner *o)
{assert(o==owner);releases++;return response;}
enum anv_native_status aluminos_anv_owner_device_status(struct aluminos_anv_owner *o)
{assert(o==owner);return response;}
enum anv_native_status aluminos_anv_owner_mark_lost(struct aluminos_anv_owner *o)
{assert(o==owner);losses++;return ANV_NATIVE_LOST;}
VkResult vk_device_set_lost(struct vk_device *device,const char *message,...)
{assert(message);device->lost++;return VK_ERROR_DEVICE_LOST;}
int main(void)
{
   struct vk_image image={0};
   assert(!aluminos_anv_image_supported(NULL));
   assert(aluminos_anv_image_supported(&image));
   image.tiling=VK_IMAGE_TILING_LINEAR;
   assert(aluminos_anv_image_supported(&image));
   for (unsigned i=0;i<4;i++) {
      image.create_flags=(uint64_t[]){VK_IMAGE_CREATE_SPARSE_BINDING_BIT,
         VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT,VK_IMAGE_CREATE_SPARSE_ALIASED_BIT,
         VK_IMAGE_CREATE_PROTECTED_BIT}[i];
      assert(!aluminos_anv_image_supported(&image));
   }
   image.create_flags=0;image.external_handle_types=1;
   assert(!aluminos_anv_image_supported(&image));
   image.external_handle_types=0;image.tiling=1000158000;
   assert(!aluminos_anv_image_supported(&image));
   image.tiling=UINT32_MAX;
   assert(!aluminos_anv_image_supported(&image));
   float priority=0.5f;
   VkDeviceQueueCreateInfo queue={VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,0,0,1,&priority};
   VkDeviceCreateInfo info={VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,0,1,&queue};
   struct anv_instance instance={owner};
   struct anv_physical_device physical={&instance};
   struct anv_device device={.physical=&physical};
   typeof(*device.info) hardware={INTEL_KMD_TYPE_ALUMINOS};device.info=&hardware;
   assert(!aluminos_anv_device_create_info_valid(NULL));
   for(unsigned invalid=0;invalid<12;invalid++) {
      VkDeviceCreateInfo bad=info;VkDeviceQueueCreateInfo bad_queue=queue;bad.pQueueCreateInfos=&bad_queue;
      switch(invalid) {
      case 0:bad.sType=999;break;
      case 1:bad.flags=1;break;
      case 2:bad.queueCreateInfoCount=0;break;
      case 3:bad.queueCreateInfoCount=3;break;
      case 4:bad.pQueueCreateInfos=NULL;break;
      case 5:bad_queue.sType=999;break;
      case 6:bad_queue.flags=1;break;
      case 7:bad_queue.queueFamilyIndex=UINT32_MAX;break;
      case 8:bad_queue.queueCount=0;break;
      case 9:bad_queue.queueCount=2;break;
      case 10:bad_queue.pQueuePriorities=NULL;break;
      case 11:bad_queue.queueFamilyIndex=2;break;
      }
      assert(!aluminos_anv_device_create_info_valid(&bad));
      assert(aluminos_anv_device_acquire(&device,&bad,1)==VK_ERROR_INITIALIZATION_FAILED);
   }
   VkDeviceQueueCreateInfo families[2] = {queue, queue};
   VkDeviceCreateInfo both = info;
   both.queueCreateInfoCount = 2;
   both.pQueueCreateInfos = families;
   assert(!aluminos_anv_device_create_info_valid(&both));
   families[1].queueFamilyIndex = 1;
   assert(aluminos_anv_device_create_info_valid(&both));
   assert(!claims);
   for(unsigned i=0;i<5;i++) {
      priority=(float[]){NAN,INFINITY,-INFINITY,-0.01f,1.01f}[i];
      assert(!aluminos_anv_device_create_info_valid(&info));
   }
   for(unsigned i=0;i<3;i++) {
      priority=(float[]){0.0f,0.5f,1.0f}[i];
      assert(aluminos_anv_device_create_info_valid(&info));
   }
   assert(aluminos_anv_device_acquire(NULL,&info,1)==VK_ERROR_INITIALIZATION_FAILED);
   assert(aluminos_anv_device_acquire(&device,&info,2)==VK_ERROR_INITIALIZATION_FAILED);
   for(unsigned status=0;status<=ANV_NATIVE_LOST;status++) {
      response=status;
      assert(aluminos_anv_device_acquire(&device,&info,1)==
             (status==ANV_NATIVE_OK?VK_SUCCESS:status==ANV_NATIVE_LOST?VK_ERROR_DEVICE_LOST:VK_ERROR_INITIALIZATION_FAILED));
      assert(aluminos_anv_device_check_status(&device.vk)==(status==ANV_NATIVE_OK?VK_SUCCESS:VK_ERROR_DEVICE_LOST));
      assert(aluminos_anv_device_release(&device)==(status==ANV_NATIVE_OK));
   }
   assert(claims==5 && releases==5 && losses==4 && device.vk.lost==4);
   return 0;
}
