/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdio.h>
#include <stdatomic.h>
#include <time.h>
#include "nvk_native_wsi_direct.c"

static atomic_uint_fast64_t clock_ns=1;
static atomic_uint allocated,registered,fences,submits,begins,restores;
static uint32_t next_context=1;
static VkResult async_result=VK_SUCCESS;
static bool async_enabled;
VkResult aluminos_nvk_enable_async(struct nvkmd_dev *d)
{assert(d);if(async_result==VK_SUCCESS)async_enabled=true;return async_result;}
static atomic_uint display_current,display_pending;
static atomic_bool gpu_ready,display_ready,fail_display;
static mtx_t event_mutex;
static cnd_t event_changed;
static atomic_uint_fast64_t event_epoch;
static atomic_uint event_refs,event_waits,event_races,fence_polls;
static atomic_bool inject_wait;
static void event_retain(void *owner){(void)owner;event_refs++;}
static void event_release(void *owner){(void)owner;assert(event_refs);event_refs--;}
static uint64_t event_snapshot(void *owner){(void)owner;return event_epoch;}
static void event_notify(void *owner)
{(void)owner;mtx_lock(&event_mutex);event_epoch++;cnd_broadcast(&event_changed);mtx_unlock(&event_mutex);}
static void event_wait(void *owner,uint64_t epoch,uint64_t deadline)
{
 (void)owner;
 if(atomic_exchange(&inject_wait,false)){gpu_ready=true;event_notify(NULL);}
 mtx_lock(&event_mutex);event_waits++;
 if(epoch!=event_epoch)event_races++;
 while(epoch==event_epoch) {
    uint64_t now=os_time_get_nano();if(now>=deadline)break;
    struct timespec until;timespec_get(&until,TIME_UTC);
    uint64_t ns=(uint64_t)until.tv_nsec+deadline-now;
    until.tv_sec+=ns/1000000000;until.tv_nsec=ns%1000000000;
    int result=cnd_timedwait(&event_changed,&event_mutex,&until);
    assert(result==thrd_success || result==thrd_timedout);
 }
 mtx_unlock(&event_mutex);
}
static const struct aluminos_nvk_completion_event event_ops={event_retain,event_release,event_snapshot,event_wait,event_notify};
VkResult aluminos_nvk_completion_acquire(struct nvkmd_dev *d,struct aluminos_nvk_event_handle *out)
{assert(d);event_retain(NULL);*out=(struct aluminos_nvk_event_handle){&event_epoch,&event_ops};return VK_SUCCESS;}
struct mock_image {uint32_t context;};
int64_t os_time_get_nano(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return (int64_t)t.tv_sec*1000000000+t.tv_nsec;}
void os_time_sleep(int64_t us){struct timespec t={us/1000000,(us%1000000)*1000};thrd_sleep(&t,NULL);}
static VkResult VKAPI_CALL fence_create(VkDevice d,const VkFenceCreateInfo *i,const VkAllocationCallbacks *a,VkFence *f)
{(void)d;(void)i;(void)a;*f=(VkFence)(uintptr_t)malloc(1);assert(*f);fences++;return VK_SUCCESS;}
static void VKAPI_CALL fence_destroy(VkDevice d,VkFence f,const VkAllocationCallbacks *a)
{(void)d;(void)a;assert(fences);fences--;free((void *)(uintptr_t)f);}
static VkResult VKAPI_CALL fence_status(VkDevice d,VkFence f)
{(void)d;assert(f);fence_polls++;return gpu_ready?VK_SUCCESS:VK_NOT_READY;}
static VkResult VKAPI_CALL fence_reset(VkDevice d,uint32_t n,const VkFence *f)
{(void)d;assert(n==1&&f[0]);return VK_SUCCESS;}
static VkResult VKAPI_CALL queue_submit(VkQueue q,uint32_t n,const VkSubmitInfo *s,VkFence f)
{assert(q&&n==1&&f&&!s->commandBufferCount&&!s->waitSemaphoreCount);submits++;return VK_SUCCESS;}
VkResult aluminos_nvk_swapchain_image_create_scanout(VkDevice d,const VkImageCreateInfo *i,VkImage *out,VkDeviceMemory *memory)
{
 (void)d;assert(async_enabled && i->format==VK_FORMAT_B8G8R8A8_UNORM);
 struct mock_image *m=calloc(1,sizeof(*m));assert(m);allocated++;
 *out=(VkImage)(uintptr_t)m;*memory=(VkDeviceMemory)(uintptr_t)m;return VK_SUCCESS;
}
void aluminos_nvk_swapchain_image_destroy(VkDevice d,VkImage image,VkDeviceMemory memory)
{(void)d;assert((uintptr_t)image==(uintptr_t)memory);if(image){assert(allocated);allocated--;free((void *)(uintptr_t)image);}}
VkResult aluminos_nvk_swapchain_image_direct(VkDevice d,VkImage image,VkDeviceMemory memory,uint32_t output,uint32_t *context)
{
 (void)d;assert(!output&&image&&(uintptr_t)image==(uintptr_t)memory&&!display_pending);
 struct mock_image *m=(void *)(uintptr_t)image;m->context=*context=next_context++;registered++;return VK_SUCCESS;
}
VkResult aluminos_nvk_direct_begin(struct nvkmd_dev *d,uint32_t output,uint32_t context,VkPresentModeKHR mode)
{
 assert(d&&!output&&!display_pending&&context!=display_current);
 if(!context){assert(mode==VK_PRESENT_MODE_FIFO_KHR);restores++;display_pending=UINT32_MAX;}
 else display_pending=context;
 begins++;if(display_ready)event_notify(NULL);return VK_SUCCESS;
}
VkResult aluminos_nvk_direct_poll(struct nvkmd_dev *d,uint32_t output,uint64_t *stamp)
{
 assert(d&&!output&&display_pending);
 if(fail_display)return VK_ERROR_DEVICE_LOST;
 if(!display_ready)return VK_NOT_READY;
 display_current=display_pending==UINT32_MAX?0:display_pending;display_pending=0;*stamp=++clock_ns;return VK_SUCCESS;
}
VkResult aluminos_nvk_direct_unregister(struct nvkmd_dev *d,uint32_t context)
{assert(d&&context&&context!=display_current&&context!=display_pending&&registered);registered--;return VK_SUCCESS;}
static void image_create(struct aluminos_wsi_consumer *c,VkImage *image,VkDeviceMemory *memory)
{
 VkImageCreateInfo info={.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,.format=VK_FORMAT_B8G8R8A8_UNORM};
 assert(c->create_image(c->context,&info,image,memory)==VK_SUCCESS);
}
static VkResult wait_receipt(struct aluminos_wsi_consumer *c,uint64_t receipt)
{
 int64_t end=os_time_get_nano()+INT64_C(2000000000);VkResult result;
 while((result=c->poll(c->context,receipt))==VK_NOT_READY && os_time_get_nano()<end)os_time_sleep(100);
 return result;
}
struct receipt_wait {struct aluminos_wsi_consumer *consumer;uint64_t receipt;VkResult result;};
static int receipt_waiter(void *argument)
{
 struct receipt_wait *w=argument;int64_t end=os_time_get_nano()+INT64_C(2000000000);
 do {w->result=w->consumer->wait_retired(w->consumer->context,w->receipt,UINT64_C(50000000));}
 while(w->result==VK_NOT_READY && os_time_get_nano()<end);
 return 0;
}
int main(void)
{
 assert(mtx_init(&event_mutex,mtx_plain)==thrd_success);
 assert(cnd_init(&event_changed)==thrd_success);
 struct nvkmd_dev native={0};
 struct nvk_device dev={.nvkmd=&native,.vk={.dispatch_table={.QueueSubmit=queue_submit,
  .CreateFence=fence_create,.DestroyFence=fence_destroy,.GetFenceStatus=fence_status,.ResetFences=fence_reset}}};
 VkDevice device=(VkDevice)&dev;struct vk_queue queue={.base={&dev.vk}};VkQueue q=(VkQueue)&queue;
 VkSwapchainCreateInfoKHR info={.presentMode=VK_PRESENT_MODE_IMMEDIATE_KHR};
 struct aluminos_wsi_consumer a={0},b={0};VkImage images[4];VkDeviceMemory memories[4];uint64_t r1,r2,r3,r4;
 async_result=VK_ERROR_FEATURE_NOT_PRESENT;
 assert(aluminos_nvk_wsi_direct(device,0,&info,&a)==VK_ERROR_FEATURE_NOT_PRESENT);
 assert(!a.context && !outputs && !allocated && !async_enabled);
 async_result=VK_SUCCESS;
 assert(aluminos_nvk_wsi_direct(device,0,&info,&a)==VK_SUCCESS);
 image_create(&a,&images[0],&memories[0]);image_create(&a,&images[1],&memories[1]);
 assert(a.submit(a.context,q,images[0],&r1)==VK_SUCCESS&&r1==1);
 assert(a.poll(a.context,r1)==VK_NOT_READY&&!begins);
 int64_t parked_until=os_time_get_nano()+INT64_C(1000000000);
 while(!event_waits && os_time_get_nano()<parked_until)os_time_sleep(100);
 assert(event_waits);
 unsigned parked_polls=fence_polls;
 os_time_sleep(20000);
 assert(fence_polls==parked_polls); /* no 100us periodic fence polling */
 gpu_ready=true;event_notify(NULL);
 assert(a.poll(a.context,r1)==VK_NOT_READY&&begins==1&&!display_current);
 assert(a.poll(a.context,r1)==VK_NOT_READY&&!display_current);
 display_ready=true;event_notify(NULL);
 /* No follow-up WSI call: the background output task must show this frame. */
 int64_t deadline=os_time_get_nano()+INT64_C(2000000000);
 while(display_current!=1 && os_time_get_nano()<deadline)os_time_sleep(100);
 assert(display_current==1);
 assert(a.poll(a.context,r1)==VK_NOT_READY);
 assert(a.wait_retired(a.context,r1,0)==VK_NOT_READY);
 assert(a.wait_presented(a.context,r1,0)==VK_SUCCESS);
 assert(a.poll(a.context,r1)==VK_NOT_READY);
 gpu_ready=false;
 assert(a.submit(a.context,q,images[1],&r2)==VK_SUCCESS&&r2==2);
 assert(a.poll(a.context,r1)==VK_NOT_READY&&display_current==1);
 display_ready=false;gpu_ready=true;event_notify(NULL);
 assert(a.poll(a.context,r1)==VK_NOT_READY&&display_pending==2&&display_current==1);
 struct receipt_wait wait={&a,r1,VK_NOT_READY};thrd_t waiter;
 assert(thrd_create(&waiter,receipt_waiter,&wait)==thrd_success);
 uint64_t observed=event_epoch;
 display_ready=true; /* Another observer acknowledges before IRQ delivery. */
 assert(a.poll(a.context,r1)==VK_SUCCESS && event_epoch>observed);
 thrd_join(waiter,NULL);assert(wait.result==VK_SUCCESS&&display_current==2);
 assert(a.wait_retired(a.context,r1,UINT64_C(50000000))==VK_SUCCESS);
 assert(a.poll(a.context,r1)==VK_SUCCESS);
 assert(a.poll(a.context,r2)==VK_NOT_READY);
 /* Recreate while the previous swapchain remains displayed. Both consumers
  * share the output; an acquired image of the retired chain may still present. */
 assert(aluminos_nvk_wsi_direct(device,0,&info,&b)==VK_SUCCESS);
 image_create(&b,&images[2],&memories[2]);image_create(&b,&images[3],&memories[3]);
 assert(b.submit(b.context,q,images[2],&r3)==VK_SUCCESS&&r3==1);
 assert(a.submit(a.context,q,images[0],&r4)==VK_SUCCESS&&r4==3);
 assert(wait_receipt(&a,r2)==VK_SUCCESS);
 assert(wait_receipt(&b,r3)==VK_SUCCESS&&display_current==1);
 unsigned before=restores;
 assert(b.prepare_destroy(b.context)==VK_SUCCESS&&restores==before);
 b.destroy_image(b.context,images[2],memories[2]);b.destroy_image(b.context,images[3],memories[3]);b.disconnect(b.context);
 assert(a.prepare_destroy(a.context)==VK_SUCCESS&&restores==before+1&&!display_current);
 assert(a.poll(a.context,r4)==VK_SUCCESS);
 a.destroy_image(a.context,images[0],memories[0]);a.destroy_image(a.context,images[1],memories[1]);a.disconnect(a.context);
 assert(!outputs&&!allocated&&!registered&&!fences&&submits==4&&!dev.vk.lost);
 /* An IRQ just before parking changes the epoch: no timeout or future
  * Acquire/Present is needed to notice producer completion. */
 assert(!event_refs);
 assert(aluminos_nvk_wsi_direct(device,0,&info,&a)==VK_SUCCESS);image_create(&a,&images[0],&memories[0]);
 gpu_ready=false;inject_wait=true;
 unsigned races=event_races;
 assert(a.submit(a.context,q,images[0],&r1)==VK_SUCCESS);
 uint32_t expected=((struct mock_image *)(uintptr_t)images[0])->context;
 deadline=os_time_get_nano()+INT64_C(1000000000);
 while(display_current!=expected && os_time_get_nano()<deadline)os_time_sleep(100);
 assert(display_current==expected && event_races>races && !inject_wait);
 assert(a.prepare_destroy(a.context)==VK_SUCCESS);
 a.destroy_image(a.context,images[0],memories[0]);assert(a.disconnect(a.context)==VK_SUCCESS);
 assert(!event_refs && !outputs);
 /* A display failure cannot release a current/pending image or its owner. */
 assert(aluminos_nvk_wsi_direct(device,0,&info,&a)==VK_SUCCESS);image_create(&a,&images[0],&memories[0]);
 assert(a.submit(a.context,q,images[0],&r1)==VK_SUCCESS);
 fail_display=true;event_notify(NULL);
 (void)a.poll(a.context,r1); /* publish the queued flip if the task has not yet */
 assert(a.poll(a.context,r1)==VK_ERROR_DEVICE_LOST);
 assert(a.prepare_destroy(a.context)==VK_ERROR_DEVICE_LOST);
 a.destroy_image(a.context,images[0],memories[0]);assert(a.disconnect(a.context)==VK_ERROR_DEVICE_LOST);
 assert(event_refs==1);
 assert(outputs&&allocated==1&&registered==1&&fences==1&&dev.vk.lost);
 thrd_join(outputs->worker,NULL); /* failed task exits; backing stays quarantined */
 puts("Direct WSI: independent output task, deferred GPU fences, display retirement, recreation, late old-chain present, restoration and quarantine verified");
}
