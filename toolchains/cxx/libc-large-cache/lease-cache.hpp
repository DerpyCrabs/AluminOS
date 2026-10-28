#pragma once
#include <stddef.h>
#include <stdint.h>
namespace aluminos_large_cache {
// Metadata owns only leases already returned by the allocator policy.
template<class Mutex, class Raw> struct Cache {
 static constexpr size_t slots=256, limit=64*1024*1024;
 struct Lease {void* base=nullptr;size_t length=0,alignment=0;};
 Mutex mutex;Lease leases[slots]{};size_t retained=0,cursor=0;
 void* take(size_t n,size_t alignment){
  mutex.lock();
  for(size_t i=0;i<slots;i++)if(leases[i].base&&leases[i].length==n&&leases[i].alignment>=alignment){auto lease=leases[i];leases[i]={};retained-=n;mutex.unlock();return lease.base;}
  mutex.unlock();return nullptr;
 }
 void release(void* p,size_t n){
  Lease evicted{};auto address=reinterpret_cast<uintptr_t>(p);
  Lease incoming{p,n,address&(~address+1)};
  if(!p||!n||n>limit){Raw::unmap(p,n);return;}
  mutex.lock();size_t index=slots;
  for(size_t i=0;i<slots;i++)if(!leases[i].base){index=i;break;}
  if(index==slots)index=cursor++%slots;
  // Keep detached eviction bytes charged until raw unmap completes.
  size_t after=retained+n;
  if(after>limit){mutex.unlock();Raw::unmap(p,n);return;}
  evicted=leases[index];leases[index]=incoming;retained=after;mutex.unlock();
  if(evicted.base){Raw::unmap(evicted.base,evicted.length);mutex.lock();retained-=evicted.length;mutex.unlock();}
 }
 // Bounded snapshot sweep. Concurrent releases may retain new leases; no lock
 // crosses native map/unmap, logging, allocator calls, or TLS initialization.
 void reclaim(){for(size_t i=0;i<slots;i++){mutex.lock();auto lease=leases[i];leases[i]={};mutex.unlock();if(lease.base){Raw::unmap(lease.base,lease.length);mutex.lock();retained-=lease.length;mutex.unlock();}}}
 size_t bytes(){mutex.lock();auto n=retained;mutex.unlock();return n;}
};
}
