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
struct scene_output {int scanouts;bool pending,timing_valid;uint64_t gpu_render_ns,gpu_copy_ns;};
struct aluminos_nvk_scene {
   int device,fence,timestamps,present_mode;
   struct scene_output outputs[2];uint32_t output_count,current_output,completed_output;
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
static int expected_mode=2;
static int aluminos_nvk_present_pool_begin(int d,int *scanout,int mode){assert(d==1&&*scanout==4&&mode==expected_mode);begins++;return VK_SUCCESS;}
static int aluminos_nvk_present_pool_poll(int d,int *scanout,uint64_t *stamp){assert(d==1&&*scanout==4);presents++;*stamp=99;return present_result;}
VkResult aluminos_nvk_scene_poll_output(struct aluminos_nvk_scene *,uint32_t,uint64_t *);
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
   struct aluminos_nvk_scene s={.present_mode=2,.device=1,.fence=2,.timestamps=3,.outputs={{.scanouts=4,.pending=true},{.scanouts=4}},.output_count=2,.timestamp_bits=8,.timestamp_period=2,.pending=true,.rendering=true};
   uint64_t stamp=0,a=0,b=0;
   fence_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&!reads&&!begins);
   fence_result=VK_SUCCESS;query_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&reads==1&&!begins&&s.rendering);
   query_result=VK_SUCCESS;present_result=VK_NOT_READY;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_NOT_READY&&reads==2&&begins==1&&!s.rendering&&!s.pending&&s.outputs[0].pending);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);
   present_result=VK_SUCCESS;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_SUCCESS&&reads==2&&begins==1&&presents==2&&!s.pending);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_SUCCESS&&a==32&&b==20);
   s.recording=true;assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);s.recording=false;
   s.outputs[0].pending=true;s.pending=true;s.rendering=true;s.timing_valid=false;s.timestamps=0;s.present_mode=0;expected_mode=0;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_SUCCESS&&reads==2);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_NOT_READY);
   // Finishing an older output must not poll or overwrite another output's
   // current render fence. Its timestamp remains scoped to that output.
   s.outputs[0].pending=true;s.outputs[0].timing_valid=true;s.outputs[0].gpu_render_ns=7;
   s.outputs[1].pending=true;s.current_output=1;s.pending=true;s.rendering=true;
   fence_result=VK_NOT_READY;unsigned before_reads=reads,before_begins=begins;
   assert(aluminos_nvk_scene_poll_output(&s,0,&stamp)==VK_SUCCESS);
   assert(s.rendering&&s.pending&&s.outputs[1].pending&&reads==before_reads&&begins==before_begins);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_SUCCESS&&a==7);
   assert(aluminos_nvk_scene_poll_output(&s,1,&stamp)==VK_NOT_READY);
   assert(aluminos_nvk_scene_poll_output(&s,2,&stamp)==VK_ERROR_UNKNOWN);
   s.current_output=0;fence_result=VK_SUCCESS;
   s.outputs[0].pending=true;s.pending=true;s.rendering=true;s.timestamps=3;query_result=VK_ERROR_DEVICE_LOST;
   assert(aluminos_nvk_scene_poll(&s,&stamp)==VK_ERROR_DEVICE_LOST&&s.failed);
   assert(aluminos_nvk_scene_gpu_times(&s,&a,&b)==VK_ERROR_UNKNOWN);
}
