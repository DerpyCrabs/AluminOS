/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#define VK_SUCCESS 0
#define VK_NOT_READY 1
#define VK_ERROR_DEVICE_LOST -4
#define VK_ERROR_INITIALIZATION_FAILED -9
#define VK_TIMEOUT 2
typedef int VkResult;
struct event_ops {uint64_t (*snapshot)(void *);void (*wait)(void *,uint64_t,uint64_t);};
struct presenter {void *scene;uint64_t submitted,completed,presented;unsigned output;bool flip_pending,failed;struct {void *owner;const struct event_ops *ops;} event;};
static uint64_t now,epoch;
static unsigned mode,waits,render_polls,flip_polls,races;
static bool rendered,flipped;
static int64_t os_time_get_nano(void){return now;}
static uint64_t snapshot(void *p){(void)p;return epoch;}
static void wait_event(void *p,uint64_t seen,uint64_t deadline)
{
 (void)p;assert(deadline>now);waits++;
 if(mode==3){now=deadline;return;}
 if(seen!=epoch){races++;return;}
 if(!rendered)rendered=true;else flipped=true;
 epoch++;
}
static VkResult retire_reader(struct presenter *p)
{
 (void)p;render_polls++;
 if(mode==2)return VK_ERROR_DEVICE_LOST;
 if(mode==1&&!rendered){rendered=true;epoch++;return VK_NOT_READY;}
 if(rendered)p->completed=p->submitted;
 return rendered?VK_SUCCESS:VK_NOT_READY;
}
static VkResult aluminos_nvk_scene_poll_output(void *scene,unsigned output,uint64_t *stamp)
{
 (void)scene;(void)output;assert(rendered);flip_polls++;
 if(flipped){*stamp=1;return VK_SUCCESS;}return VK_NOT_READY;
}
static VkResult aluminos_nvk_scene_retire(void *scene){(void)scene;return mode==2?VK_ERROR_DEVICE_LOST:VK_SUCCESS;}
/* PRODUCTION */
int main(void)
{
 const struct event_ops ops={snapshot,wait_event};
 struct presenter retained={.scene=&mode,.submitted=1,.flip_pending=true,.event={NULL,&ops}};
 rendered=true;
 assert(wait_presented(&retained,1,0)==VK_NOT_READY);
 assert(wait_retired(&retained,1,0)==VK_SUCCESS);
 flipped=true;
 assert(wait_presented(&retained,1,0)==VK_SUCCESS);
 for(mode=0;mode<4;mode++) {
  now=1;epoch=waits=render_polls=flip_polls=races=0;rendered=flipped=false;
  struct presenter p={.flip_pending=true,.event={NULL,&ops}};
  VkResult result=wait_output(&p);
  if(mode<2){assert(result==VK_SUCCESS&&!p.flip_pending);assert(waits==2);assert(races==(mode==1));}
  else if(mode==2){assert(result==VK_ERROR_DEVICE_LOST&&!waits&&!flip_polls);}
  else {assert(result==VK_ERROR_DEVICE_LOST&&p.failed&&waits==20&&!flip_polls);}
 }
 for(mode=0;mode<4;mode++) {
  now=1;epoch=waits=render_polls=flip_polls=races=0;rendered=flipped=false;
  struct presenter p={.scene=&mode,.submitted=2,.event={NULL,&ops}};
  assert(wait_retired(&p,3,10)==VK_ERROR_INITIALIZATION_FAILED);
  assert(wait_retired(&p,2,0)==(mode==2?VK_ERROR_DEVICE_LOST:VK_NOT_READY));
  /* Reset a race injected by the zero-timeout observation. */
  rendered=false;epoch=0;
  VkResult r=wait_retired(&p,2,1000000000);
  if(mode<2){assert(r==VK_SUCCESS && p.completed==2);assert(waits==1);}
  else if(mode==2){assert(r==VK_ERROR_DEVICE_LOST && !waits);}
  else {assert(r==VK_TIMEOUT && !p.failed);assert(wait_retired(&p,2,UINT64_MAX)==VK_ERROR_DEVICE_LOST && p.failed);}
  rendered=true;
  if(mode<2)assert(prepare_destroy(&p)==VK_SUCCESS && !p.flip_pending);
  else assert(prepare_destroy(&p)==VK_ERROR_DEVICE_LOST);
 }
 return 0;
}
