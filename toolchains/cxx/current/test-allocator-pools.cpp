// SPDX-License-Identifier: MIT
#include "services/AllocatorPools.h"
#include <frg/sharded_slab.hpp>
#include <atomic>
#include <mutex>
#include <thread>
#include <barrier>
#include <cassert>
#include <cstdlib>
#include <cstring>
#include <cstdio>
#include <sys/mman.h>
static std::atomic<unsigned> maps { 0 }, owners { 0 };
struct Policy {
    using mutex_type = std::mutex;
    static constexpr bool support_overaligned = true;
    void* map(size_t size) {
        auto* p=mmap(nullptr,size,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
        assert(p!=MAP_FAILED); ++maps; return p;
    }
    void unmap(void* p,size_t size) { assert(!munmap(p,size)); }
};
struct Backing {static void* allocate(size_t size) {++owners;return std::malloc(size);}};
using Domain=frg::sharded_slab::domain<Policy>;
using Pool=frg::sharded_slab::pool<Policy>;
using Registry=AluminOS::AllocatorPools<Pool,std::mutex,Backing>;
int main() {
    Domain domain;Registry registry;auto* root=registry.acquire(&domain);
    void* retained=nullptr;unsigned steady_maps=0;
    for(unsigned i=0;i<128;++i) {
        std::thread([&] {
            auto* owner=registry.acquire(&domain);
            if(retained) {for(unsigned j=0;j<32768;++j)assert(static_cast<unsigned char*>(retained)[j]==0x71);owner->pool.deallocate(retained);}
            void* objects[7];
            for(auto& object:objects) {object=owner->pool.allocate(32768);assert(object);std::memset(object,0x71,32768);}
            retained=objects[0];
            for(unsigned j=1;j<7;++j)owner->pool.deallocate(objects[j]);
            registry.release(owner);assert(!owner);
        }).join();
        if(i%2) {root->pool.deallocate(retained);retained=nullptr;}
        if(i==8)steady_maps=maps;
        if(i>8)assert(maps==steady_maps);
    }
    if(retained)root->pool.deallocate(retained);
    assert(owners==2);
    std::barrier rendezvous(4);std::thread workers[4];Registry::Owner* active[4]{};
    for(unsigned i=0;i<4;++i)workers[i]=std::thread([&,i]{
        active[i]=registry.acquire(&domain);rendezvous.arrive_and_wait();
        for(unsigned j=0;j<4;++j)if(j!=i)assert(active[i]!=active[j]);
        auto* p=active[i]->pool.allocate(64);assert(p);
        rendezvous.arrive_and_wait();active[i]->pool.deallocate(p);
        registry.release(active[i]);
    });
    for(auto& worker:workers)worker.join();
    assert(owners==5);registry.release(root);
    std::puts("allocator-pools: 128 exits, late frees, stable backing and concurrent owners verified");
}
