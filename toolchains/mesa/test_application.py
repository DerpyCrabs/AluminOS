import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest


class ApplicationAdmission(unittest.TestCase):
    def test_instance_admission_and_release(self):
        root=Path(__file__).resolve().parents[2];mesa=root/'toolchains/mesa'
        source=(mesa/'nvk_native.c').read_text()
        context=source[source.index('struct native_instance_context {'):source.index('bool aluminos_nvk_build_id')]
        lifecycle=source[source.index('void aluminos_nvk_finish('):source.index('VkResult aluminos_nvk_enumerate(')]
        parent=root/'target/native-application-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent))
        fixture='''#include "nvk_native_application.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>
struct fake_instance {void *native_context;};
static unsigned leases,created;
static VkResult admission=VK_SUCCESS,creation=VK_SUCCESS;
static struct fake_instance *nvk_instance_from_handle(VkInstance i){return (void*)i;}
static VkResult nvk_CreateInstance(const VkInstanceCreateInfo *info,const VkAllocationCallbacks *a,VkInstance *out){
 (void)a;assert(info);if(creation!=VK_SUCCESS)return creation;
 *out=(VkInstance)calloc(1,sizeof(struct fake_instance));assert(*out);created++;return VK_SUCCESS;
}
'''+context+lifecycle+'''
static void release(void *owner){assert(owner==(void*)42 && leases);leases--;}
VkResult aluminos_window_v1_gpu_acquire(struct aluminos_nvk_application_gpu *out){
 if(admission!=VK_SUCCESS)return admission;
 leases++;*out=(struct aluminos_nvk_application_gpu){.owner=(void*)42,.release=release};return VK_SUCCESS;
}
static void driver_function(void){}
static unsigned surface_refs,enumerations;
static VkResult enumeration=VK_SUCCESS;
static VkResult enumerate(VkInstance i,uint32_t *count,VkPhysicalDevice *out){
 assert(i==(VkInstance)(uintptr_t)7 && *count==1 && surface_refs==1);enumerations++;
 *count=1;*out=(VkPhysicalDevice)(uintptr_t)8;return enumeration;
}
static VkResult retain(void *p){assert(p==(void*)43);surface_refs++;return VK_SUCCESS;}
static void drop_window(void *p){assert(p==(void*)43 && surface_refs);surface_refs--;}
static VkResult snapshot(void *p,VkExtent2D *out){assert(p==(void*)43 && surface_refs>=2);*out=(VkExtent2D){80,60};return VK_SUCCESS;}
static void *custom_alloc(void *user,size_t size,size_t align,VkSystemAllocationScope scope){
 (void)user;(void)align;(void)scope;assert(surface_refs==1);return malloc(size);
}
static void custom_free(void *user,void *p){(void)user;free(p);}
VkResult aluminos_window_v1_surface_owner(uint64_t token,struct aluminos_wsi_window *out){
 if(token!=123)return VK_ERROR_SURFACE_LOST_KHR;
 surface_refs++; /* The bridge receives one owned temporary lease. */
 *out=(struct aluminos_wsi_window){.owner=(void*)43,.retain=retain,.release=drop_window,.snapshot=snapshot};return VK_SUCCESS;
}
VkResult aluminos_nvk_surface_create(VkPhysicalDevice p,const struct aluminos_wsi_window *w,const VkAllocationCallbacks *a,VkSurfaceKHR *out){
 assert(p==(VkPhysicalDevice)(uintptr_t)8);return aluminos_wsi_surface_create((VkInstance)(uintptr_t)7,w,(VkExtent2D){100,100},a,out);
}
VkBool32 aluminos_nvk_presentation_support(VkInstance i,VkPhysicalDevice p,uint32_t family){
 return i==(VkInstance)(uintptr_t)7 && p==(VkPhysicalDevice)(uintptr_t)8 && family==0;
}
PFN_vkVoidFunction aluminos_nvk_instance_proc(VkInstance i,const char *name){
 assert(i==(VkInstance)(uintptr_t)7);
 if(!strcmp(name,"vkEnumeratePhysicalDevices"))return (PFN_vkVoidFunction)enumerate;
 return !strcmp(name,"vkCreateDevice")?driver_function:NULL;
}
int main(void){
 PFN_vkGetInstanceProcAddr proc=(void*)aluminos_window_v1_vulkan_proc(NULL,"vkGetInstanceProcAddr");
 assert(proc==(PFN_vkGetInstanceProcAddr)aluminos_window_v1_vulkan_proc);
 PFN_vkCreateInstance create=(void*)proc(NULL,"vkCreateInstance");
 VkInstanceCreateInfo info={.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};VkInstance instance=(void*)99;
 admission=VK_ERROR_DEVICE_LOST;assert(create(&info,NULL,&instance)==VK_ERROR_DEVICE_LOST && !instance && !leases && !created);
 admission=VK_SUCCESS;creation=VK_ERROR_OUT_OF_HOST_MEMORY;
 assert(create(&info,NULL,&instance)==VK_ERROR_OUT_OF_HOST_MEMORY && !instance && !leases && !created);
 creation=VK_SUCCESS;assert(create(&info,NULL,&instance)==VK_SUCCESS && instance && leases==1 && created==1);
 aluminos_nvk_finish(nvk_instance_from_handle(instance)->native_context);free(instance);assert(!leases);
 assert(proc((VkInstance)(uintptr_t)7,"vkCreateDevice")==driver_function);
 assert(!proc(NULL,NULL));
 VkSurfaceKHR surface=(VkSurfaceKHR)(uintptr_t)99;instance=(VkInstance)(uintptr_t)7;
 assert(aluminos_window_v1_vulkan_surface(999,instance,NULL,&surface)==VK_ERROR_SURFACE_LOST_KHR && !surface && !enumerations);
 enumeration=VK_INCOMPLETE;
 assert(aluminos_window_v1_vulkan_surface(123,instance,NULL,&surface)==VK_ERROR_INITIALIZATION_FAILED && !surface && !surface_refs);
 enumeration=VK_ERROR_DEVICE_LOST;
 assert(aluminos_window_v1_vulkan_surface(123,instance,NULL,&surface)==VK_ERROR_DEVICE_LOST && !surface && !surface_refs);
 enumeration=VK_SUCCESS;
 VkAllocationCallbacks custom={.pfnAllocation=custom_alloc,.pfnFree=custom_free};
 assert(aluminos_window_v1_vulkan_surface(123,instance,&custom,&surface)==VK_SUCCESS && surface && surface_refs==1);
 assert(aluminos_window_v1_vulkan_support(instance,(VkPhysicalDevice)(uintptr_t)8,0));
 assert(!aluminos_window_v1_vulkan_support(instance,(VkPhysicalDevice)(uintptr_t)8,1));
 assert(!aluminos_window_v1_vulkan_support(NULL,(VkPhysicalDevice)(uintptr_t)8,0));
 aluminos_wsi_surface_destroy(instance,surface);assert(!surface_refs);
 aluminos_nvk_finish(NULL);
}
'''
        (out/'test.c').write_text(fixture)
        headers=root/'target/mesa-dev/host-source/include'
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-I'+str(mesa),'-I'+str(headers),
            str(out/'test.c'),str(mesa/'nvk_native_application.c'),str(mesa/'nvk_native_wsi.c'),'-o',str(out/'test')],check=True)
        subprocess.run([str(out/'test')],check=True,timeout=5)


if __name__=='__main__':unittest.main()
