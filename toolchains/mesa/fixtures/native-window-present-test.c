/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain_dispatch.c"
#include <stdio.h>
#include <assert.h>
#include <stdint.h>
struct u_cnd_monotonic { int unused; };
#define MIN2(a,b) ((a)<(b)?(a):(b))
#define os_time_get_absolute_timeout(t) (monotonic_ns()+(t))
#define os_time_get_nano() monotonic_ns()
#define timespec_from_nsec(ts,end) ((void)(ts))
#define u_cnd_monotonic_broadcast(c) ((void)(c))
#define u_cnd_monotonic_timedwait(c,m,t) thrd_timedout

static uint64_t displayed;
static VkResult aluminos_desktop_present_status(uintptr_t chain, uint64_t receipt)
{
   assert(chain==42);
   return receipt<=displayed ? VK_SUCCESS : VK_NOT_READY;
}
#include "window-waits.h"
static VkResult VKAPI_CALL signaled(VkDevice d,VkFence f){(void)d; (void)f;return VK_SUCCESS;}
int main(void){
 struct vk_device dev={.dispatch_table.GetFenceStatus=signaled};
 struct desktop_chain chain={.timeline=42,.serial=1,.device=(VkDevice)&dev};
 struct desktop_slot slot={.chain=&chain,.serial=1,.retained=true};
 chain.slots=&slot;
 struct native_swapchain sc={.device=chain.device,.last_present_id=7,.present_ids={{7,1}},.consumer={.context=&chain,.poll=desktop_poll,.wait_retired=desktop_wait,.wait_presented=desktop_presented}};
 mtx_init(&sc.mutex,mtx_plain);mtx_init(&chain.mutex,mtx_plain);
 VkSwapchainKHR h=(VkSwapchainKHR)(uintptr_t)&sc;
 assert(nvk_WaitForPresentKHR(chain.device,h,7,0)==VK_TIMEOUT);
 displayed=1;
 assert(nvk_WaitForPresentKHR(chain.device,h,7,0)==VK_SUCCESS);
 assert(slot.retained && desktop_poll(&chain,1)==VK_NOT_READY);
 desktop_release(&slot);
 assert(desktop_poll(&chain,1)==VK_SUCCESS);
 // Releasing a displaced frame permits reuse without confirming a flip.
 chain.serial=slot.serial=2;
 sc.last_present_id=8;
 sc.present_ids[1]=(struct present_id_entry){8,2};
 assert(desktop_poll(&chain,2)==VK_SUCCESS);
 assert(nvk_WaitForPresentKHR(chain.device,h,8,0)==VK_TIMEOUT);
 displayed=3;
 assert(nvk_WaitForPresentKHR(chain.device,h,8,0)==VK_SUCCESS);
 mtx_destroy(&sc.mutex);
 mtx_destroy(&chain.mutex);
}
