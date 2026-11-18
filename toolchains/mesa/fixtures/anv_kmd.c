/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdlib.h>
#define ALUMINOS_ANV_NATIVE_H
#include "../anv_native_kmd.c"
static unsigned calls;
static uint64_t recorded_address,recorded_size;
static bool recorded_install;
static enum anv_native_status provider_result;
VkResult vk_device_set_lost(struct vk_device *device,const char *message,...)
{(void)message;device->lost++;return VK_ERROR_DEVICE_LOST;}
static enum anv_native_status allocate_stub(void *p,uint64_t s,uint8_t pat,struct anv_native_allocation *o)
{(void)p;(void)s;(void)pat;(void)o;abort();}
static enum anv_native_status release_stub(void *p,uint64_t t)
{(void)p;(void)t;abort();}
static enum anv_native_status bind_stub(void *p,uint64_t t,uint64_t a,uint64_t s,uint8_t pat)
{(void)p;(void)t;(void)a;(void)s;(void)pat;abort();}
static enum anv_native_status unbind_stub(void *p,uint64_t t,uint64_t a,uint64_t s)
{(void)p;(void)t;(void)a;(void)s;abort();}
static enum anv_native_status zero_stub(void *p,uint64_t a,uint64_t s,bool install)
{assert(p==&calls);calls++;recorded_address=a;recorded_size=s;recorded_install=install;return provider_result;}
int main(void)
{
   const struct anv_native_memory_ops ops={allocate_stub,release_stub,bind_stub,unbind_stub,NULL,zero_stub,NULL, NULL, NULL, NULL};
   struct aluminos_anv_owner *o=aluminos_anv_owner_create(&calls,&ops);
   assert(o && aluminos_anv_owner_claim(o)==ANV_NATIVE_OK);
   struct anv_instance instance={.native_owner=o};
   struct anv_physical_device physical={.instance=&instance,.va.null_initialized_heap={0x8000000000ull,8ull<<30}};
   struct anv_device device={.physical=&physical};
   __typeof__(*device.info) info={.kmd_type=INTEL_KMD_TYPE_ALUMINOS};device.info=&info;
   struct anv_vm_bind valid={.address=physical.va.null_initialized_heap.addr,.size=physical.va.null_initialized_heap.size,.op=ANV_VM_BIND};
   for(unsigned i=0;i<12;i++) {
      struct anv_vm_bind b=valid;
      struct anv_sparse_submission s={.binds=&b,.binds_len=1,.binds_capacity=1};
      enum anv_vm_bind_flags f=ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE;
      switch(i){
      case 0:s.queue=&device;break;case 1:s.binds=NULL;break;
      case 2:s.binds_len=2;break;case 3:s.binds_capacity=0;break;
      case 4:s.wait_count=1;break;case 5:s.signal_count=1;break;
      case 6:f=ANV_VM_BIND_FLAG_NONE;break;case 7:b.bo=(void*)&device;break;
      case 8:b.bo_offset=4096;break;case 9:b.address+=4096;break;
      case 10:b.size-=4096;break;case 11:b.op=ANV_VM_UNBIND_ALL;break;
      }
      assert(sparse(&device,&s,f)==VK_ERROR_FEATURE_NOT_PRESENT);
      assert(calls==0);
   }
   struct anv_sparse_submission s={.binds=&valid,.binds_len=1,.binds_capacity=1};
   assert(sparse(&device,NULL,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_ERROR_FEATURE_NOT_PRESENT);
   assert(sparse(NULL,&s,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_ERROR_FEATURE_NOT_PRESENT);
   provider_result=ANV_NATIVE_NOMEM;
   assert(sparse(&device,&s,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_ERROR_OUT_OF_DEVICE_MEMORY);
   provider_result=ANV_NATIVE_OK;
   assert(sparse(&device,&s,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_SUCCESS);
   assert(calls==2 && recorded_address==valid.address && recorded_size==valid.size && recorded_install);
   valid.op=ANV_VM_UNBIND;
   provider_result=ANV_NATIVE_LOST;
   assert(sparse(&device,&s,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_ERROR_DEVICE_LOST);
   assert(calls==3 && !recorded_install && device.vk.lost==1);
   assert(sparse(&device,&s,ANV_VM_BIND_FLAG_SIGNAL_BIND_TIMELINE)==VK_ERROR_DEVICE_LOST);
   assert(calls==3 && device.vk.lost==2);
   return 0;
}
