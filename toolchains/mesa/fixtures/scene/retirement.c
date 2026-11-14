#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <assert.h>
typedef int VkResult;
#define VK_SUCCESS 0
#define VK_NOT_READY 1
#define VK_ERROR_DEVICE_LOST -4
struct event_ops {uint64_t (*snapshot)(void*);void (*wait)(void*,uint64_t,uint64_t);void (*release)(void*);};
struct aluminos_nvk_event_handle {void *owner;const struct event_ops *ops;};
struct scene_output {bool pending;};
struct aluminos_nvk_scene {bool failed,rendering;unsigned output_count;struct scene_output *outputs;void *device;};
struct dev {void *nvkmd;};
static struct dev device;
static struct dev *nvk_device_from_handle(void *p){(void)p;return &device;}
static uint64_t now,epoch;
static unsigned acquired,released,waited,polls,freed,mode,progress;
static int64_t os_time_get_nano(void){return now;}
static uint64_t snapshot(void *p){(void)p;return epoch;}
static void wait_event(void *p,uint64_t seen,uint64_t deadline){
 (void)p;assert(deadline>now);waited++;
 if(mode==2){now=deadline;return;}
 if(seen!=epoch)return;
 progress++;epoch++;
}
static void release(void *p){(void)p;released++;}
static const struct event_ops ops={snapshot,wait_event,release};
static VkResult aluminos_nvk_completion_acquire(void *d,struct aluminos_nvk_event_handle *e){
 (void)d;if(mode==4)return VK_ERROR_DEVICE_LOST;
 acquired++;*e=(struct aluminos_nvk_event_handle){NULL,&ops};return VK_SUCCESS;
}
static VkResult aluminos_nvk_scene_poll_output(struct aluminos_nvk_scene *s,unsigned i,uint64_t *stamp){
 assert(i<s->output_count && s->outputs[i].pending);polls++;
 if(mode==3)return VK_ERROR_DEVICE_LOST;
 if(mode==1 && progress==0){progress=1;epoch++;return VK_NOT_READY;}
 if(progress==0)return VK_NOT_READY;
 s->rendering=false;
 if(progress<i+2)return VK_NOT_READY;
 s->outputs[i].pending=false;*stamp=i+100;return VK_SUCCESS;
}
/* RETIRE */
/* DESTROY_GATE */
int main(void){
 for(mode=0;mode<5;mode++){
  now=1;epoch=acquired=released=waited=polls=freed=progress=0;
  struct scene_output outputs[2]={{true},{true}};
  struct aluminos_nvk_scene s={.rendering=true,.outputs=outputs,.output_count=2};
  VkResult r=aluminos_nvk_scene_retire(&s);
  if(mode<2){
   assert(r==VK_SUCCESS && !s.failed && !s.rendering && !outputs[0].pending && !outputs[1].pending);
   assert(acquired==1 && released==1 && waited==3);
   assert(aluminos_nvk_scene_destroy(&s)==VK_SUCCESS);assert(freed==1 && acquired==1);
  }else{
   assert(r==VK_ERROR_DEVICE_LOST && s.failed && outputs[0].pending && outputs[1].pending);
   assert(acquired==released);if(mode==2)assert(waited==20);else assert(!waited);
   unsigned old=polls;assert(aluminos_nvk_scene_destroy(&s)==VK_ERROR_DEVICE_LOST);assert(!freed && polls==old);
  }
 }
 /* Partial initialization and already-retired scenes need no event/device. */
 mode=0;acquired=released=freed=0;
 struct aluminos_nvk_scene partial={0};aluminos_nvk_scene_destroy(&partial);
 assert(freed==1 && !acquired && !released);
 assert(aluminos_nvk_scene_retire(NULL)==VK_SUCCESS);
 return 0;
}
