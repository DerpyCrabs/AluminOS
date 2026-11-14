/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#define VK_SUCCESS 0
#define VK_NOT_READY 1
#define VK_ERROR_DEVICE_LOST -4
typedef int VkResult;
struct event_ops {uint64_t (*snapshot)(void *);void (*wait)(void *,uint64_t,uint64_t);};
struct presenter {void *scene;unsigned output;bool flip_pending,failed;struct {void *owner;const struct event_ops *ops;} event;};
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
 return rendered?VK_SUCCESS:VK_NOT_READY;
}
static VkResult aluminos_nvk_scene_poll_output(void *scene,unsigned output,uint64_t *stamp)
{
 (void)scene;(void)output;assert(rendered);flip_polls++;
 if(flipped){*stamp=1;return VK_SUCCESS;}return VK_NOT_READY;
}
/* PRODUCTION */
int main(void)
{
 const struct event_ops ops={snapshot,wait_event};
 for(mode=0;mode<4;mode++) {
  now=1;epoch=waits=render_polls=flip_polls=races=0;rendered=flipped=false;
  struct presenter p={.flip_pending=true,.event={NULL,&ops}};
  VkResult result=wait_output(&p);
  if(mode<2){assert(result==VK_SUCCESS&&!p.flip_pending);assert(waits==2);assert(races==(mode==1));}
  else if(mode==2){assert(result==VK_ERROR_DEVICE_LOST&&!waits&&!flip_polls);}
  else {assert(result==VK_ERROR_DEVICE_LOST&&p.failed&&waits==20&&!flip_polls);}
 }
 return 0;
}
