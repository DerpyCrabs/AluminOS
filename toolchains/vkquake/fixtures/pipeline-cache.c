/* Exercise the production cache helper with a bounded fake Vulkan device. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
typedef bool qboolean;
typedef uintptr_t VkPipelineCache;
typedef int SDL_Mutex;
#define VK_NULL_HANDLE 0
#define VK_SUCCESS 0
#define VK_UUID_SIZE 16
#define VK_PIPELINE_CACHE_HEADER_VERSION_ONE 1
#define VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO 17
typedef struct {int sType;size_t initialDataSize;const void *pInitialData;} VkPipelineCacheCreateInfo;
static struct {int device;struct {uint32_t vendorID,deviceID;unsigned char pipelineCacheUUID[16];} device_properties;} vulkan_globals;
static size_t loaded;
static unsigned created,destroyed,mutexes;
static int reject_once;
static unsigned char blob[40];
static SDL_Mutex *SDL_CreateMutex(void){mutexes++;return malloc(sizeof(SDL_Mutex));}
static void SDL_DestroyMutex(SDL_Mutex *m){assert(mutexes);mutexes--;free(m);}
static int vkCreatePipelineCache(int d,const VkPipelineCacheCreateInfo *ci,const void *a,VkPipelineCache *out)
{
    (void)d;(void)a;
    if(reject_once){reject_once=0;return -1;}
    loaded=ci->initialDataSize;created++;*out=1;return VK_SUCCESS;
}
static int vkGetPipelineCacheData(int d,VkPipelineCache c,size_t *size,void *out)
{
    (void)d;assert(c);
    if(out){assert(*size>=sizeof(blob));memcpy(out,blob,sizeof(blob));}
    *size=sizeof(blob);return VK_SUCCESS;
}
static void vkDestroyPipelineCache(int d,VkPipelineCache c,const void *a)
{(void)d;(void)a;assert(c);destroyed++;}

/* CACHE_HELPERS */

static void start(void){PipelineCacheInit();PipelineCacheCreate();assert(pipeline_cache);}
static void stop(void){R_ShutdownPipelineCache();assert(!pipeline_cache && !pipeline_cache_mutex && !mutexes);}
int main(int argc,char **argv)
{
    assert(argc==2);assert(!setenv("XDG_CACHE_HOME",argv[1],1));
    vulkan_globals.device_properties.vendorID=0x10de;
    vulkan_globals.device_properties.deviceID=0x2531;
    memset(vulkan_globals.device_properties.pipelineCacheUUID,7,16);
    uint32_t header[]={32,1,0x10de,0x2531};
    memcpy(blob,header,sizeof(header));memcpy(blob+16,vulkan_globals.device_properties.pipelineCacheUUID,16);
    assert(!PipelineCacheValid(blob,31));assert(PipelineCacheValid(blob,sizeof(blob)));
    start();assert(loaded==0);stop();
    start();assert(loaded==sizeof(blob));stop();
    FILE *f=fopen(pipeline_cache_path,"r+b");assert(f);assert(!fseek(f,8,SEEK_SET));
    uint32_t wrong=0;assert(fwrite(&wrong,sizeof(wrong),1,f)==1);assert(!fclose(f));
    start();assert(loaded==0);stop();
    reject_once=1;start();assert(loaded==0);stop();
    f=fopen(pipeline_cache_path,"wb");assert(f);
    assert(!ftruncate(fileno(f),PIPELINE_CACHE_LIMIT+1));assert(!fclose(f));
    start();assert(loaded==0);stop();
    char bad[4096];snprintf(bad,sizeof(bad),"%s/not-a-directory",argv[1]);
    f=fopen(bad,"wb");assert(f);assert(!fclose(f));assert(!setenv("XDG_CACHE_HOME",bad,1));
    start();assert(loaded==0);stop();
    assert(!unsetenv("XDG_CACHE_HOME"));assert(!unsetenv("HOME"));
    start();assert(!pipeline_cache_path[0] && loaded==0);stop();
    R_ShutdownPipelineCache();assert(created==destroyed);
    return 0;
}
