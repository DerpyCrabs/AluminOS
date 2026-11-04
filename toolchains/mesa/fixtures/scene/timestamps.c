/* SPDX-License-Identifier: MIT */
#include "nvk_native_timestamps.h"
#include <assert.h>
#include <stddef.h>
#include <math.h>
typedef int VkResult;
#define VK_SUCCESS 0
#define VK_NOT_READY 1
#define VK_ERROR_DEVICE_LOST -4
#define VK_ERROR_UNKNOWN -13
#define VK_QUERY_RESULT_64_BIT 1
struct aluminos_nvk_scene {
   int device,fence,timestamps,scanout;
   uint32_t timestamp_bits;float timestamp_period;
   uint64_t gpu_render_ns,gpu_copy_ns;
   bool failed,pending,rendering,recording,timing_valid;
};
static int fence_result,query_result,present_result;
static unsigned reads,begins,presents;
static int fence(int device,int f){assert(device==1&&f==2);return fence_result;}
static int queries(int d,int q,unsigned first,unsigned count,size_t size,void *out,size_t stride,unsigned flags) {
   assert(d==1&&q==3&&first==0&&count==3&&size==24&&stride==8);
   assert(flags==VK_QUERY_RESULT_64_BIT);reads++;
   uint64_t *v=out;v[0]=250;v[1]=10;v[2]=20;return query_result;
}
static struct {int (*GetFenceStatus)(int,int);int (*GetQueryPoolResults)(int,int,unsigned,unsigned,size_t,void*,size_t,unsigned);} vk={fence,queries};
#define VK(s) (&vk)
static int aluminos_nvk_present_begin(int d,int *scanout){assert(d==1&&*scanout==4);begins++;return VK_SUCCESS;}
static int aluminos_nvk_present_poll(int d,int *scanout,uint64_t *stamp){assert(d==1&&*scanout==4);presents++;*stamp=99;return present_result;}
/* PRODUCTION */
int main(void) {
   uint64_t ns=99;
   assert(aluminos_nvk_timestamp_ns(250,10,8,2,&ns)&&ns==32);
   assert(aluminos_nvk_timestamp_ns(UINT64_MAX-3,4,64,0.5f,&ns)&&ns==4);
   assert(!aluminos_nvk_timestamp_ns(0,1,0,1,&ns));
   assert(!aluminos_nvk_timestamp_ns(0,1,65,1,&ns));
   assert(!aluminos_nvk_timestamp_ns(0,1,64,NAN,&ns));
   assert(!aluminos_nvk_timestamp_ns(0,1,64,INFINITY,&ns));
   assert(!aluminos_nvk_timestamp_ns(0,UINT64_MAX,64,2,&ns));
   struct aluminos_nvk_scene s={.device=1,.fence=2,.timestamps=3,.scanout=4,.timestamp_bits=8,.timestamp_period=2,.pending=true,.rendering=true};
   uint64_t stamp=0,a=0,b=0;
   fence_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&!reads&&!begins);
   fence_result=VK_SUCCESS;query_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&reads==1&&!begins&&s.rendering);
   query_result=VK_SUCCESS;present_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&reads==2&&begins==1&&!s.rendering&&s.pending);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);
   present_result=VK_SUCCESS;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_SUCCESS&&reads==2&&begins==1&&presents==2&&!s.pending);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_SUCCESS&&a==32&&b==20);
   s.recording=true;assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);s.recording=false;
   s.pending=true;s.rendering=true;s.timing_valid=false;s.timestamps=0;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_SUCCESS&&reads==2);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);
   s.pending=true;s.rendering=true;s.timestamps=3;query_result=VK_ERROR_DEVICE_LOST;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_ERROR_DEVICE_LOST&&s.failed);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_ERROR_UNKNOWN);
}
