#pragma once
#include <frg/sharded_slab.hpp>
#include <sys/mman.h>
#include <cstdlib>
#include <mutex>
// Linux-only backing policy, following ../working-set.cpp. No native API emulation.
struct HostPolicy {
 using mutex_type=std::mutex;
 static constexpr bool support_overaligned=true;
 void *map(size_t n) {
  void *p=mmap(nullptr,n,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
  if(p==MAP_FAILED)std::abort();return p;
 }
 void *map(size_t n,size_t a) {
  uintptr_t p=reinterpret_cast<uintptr_t>(map(n+a));
  auto q=(p+a-1)&~(a-1);
  if(q>p && munmap(reinterpret_cast<void*>(p),q-p))std::abort();
  if(p+a>q && munmap(reinterpret_cast<void*>(q+n),p+a-q))std::abort();
  return reinterpret_cast<void*>(q);
 }
 void unmap(void *p,size_t n){if(munmap(p,n))std::abort();}
};
using MemoryPool=frg::sharded_slab::pool<HostPolicy>;
inline MemoryPool &getMemoryPool(){
 static frg::sharded_slab::domain<HostPolicy> domain;
 static thread_local MemoryPool pool{&domain};return pool;
}
