// Real pinned frg pool, counting real mmap backing; no model allocator.
#include <frg/sharded_slab.hpp>
#include <frg/spinlock.hpp>
#include <sys/mman.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
struct Mapping {void* pointer; size_t bytes;};
static Mapping mappings[256];
static size_t mapping_count;
static void require(bool condition, char const* reason) {
    if (!condition) {std::fprintf(stderr,"FAIL %s maps=%zu\n",reason,mapping_count);std::exit(1);}
}
struct Policy {
    using mutex_type=frg::simple_spinlock;
    static constexpr bool support_overaligned=true;
    void* map(size_t bytes) {return map(bytes,4096);}
    void* map(size_t bytes,size_t alignment) {
        require(mapping_count<256,"bounded counting storage");
        auto raw=mmap(nullptr,bytes+alignment,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
        require(raw!=MAP_FAILED,"real mmap");
        auto base=reinterpret_cast<uintptr_t>(raw);
        auto aligned=(base+alignment-1)&~(alignment-1);
        if(aligned>base)require(munmap(raw,aligned-base)==0,"prefix trim");
        if(aligned+bytes<base+bytes+alignment)require(munmap(reinterpret_cast<void*>(aligned+bytes),base+bytes+alignment-aligned-bytes)==0,"suffix trim");
        auto result=reinterpret_cast<void*>(aligned);
        mappings[mapping_count++]={result,bytes};return result;
    }
    void unmap(void* pointer,size_t bytes) {require(munmap(pointer,bytes)==0,"real munmap");}
};
using Domain=frg::sharded_slab::domain<Policy>;
using Pool=frg::sharded_slab::pool<Policy>;
static void finish() {
    for(size_t n=0;n<mapping_count;++n)require(munmap(mappings[n].pointer,mappings[n].bytes)==0,"test teardown");
    mapping_count=0;
}
static void pattern(void* object,size_t size,unsigned char value) {std::memset(object,value,size);}
static void verify(void* object,size_t size,unsigned char value) {
    auto bytes=static_cast<unsigned char*>(object);
    for(size_t i=0;i<size;++i)require(bytes[i]==value,"retained live contents");
}
static void churn(unsigned owner_frees) {
    Domain domain;Pool owner{&domain};Pool remote{&domain};
    for(unsigned round=0;round<16;++round) {
        void* objects[7];
        for(unsigned i=0;i<7;++i) {objects[i]=owner.allocate(32768);require(objects[i],"real frg allocation");pattern(objects[i],32768,static_cast<unsigned char>(i+1));}
        require(mapping_count==1,"32768 bounded chunk reuse");
        for(unsigned i=0;i<7;++i) {
            for(unsigned live=i;live<7;++live)verify(objects[live],32768,static_cast<unsigned char>(live+1));
            (i<owner_frees?owner:remote).deallocate(objects[i]);
        }
    }
    std::printf("PASS 32768 owner=%u remote=%u maps=%zu\n",owner_frees,7-owner_frees,mapping_count);
}
static void threshold16384() {
    Domain domain;Pool owner{&domain};void* original[15];
    for(unsigned i=0;i<15;++i) {original[i]=owner.allocate(16384);require(original[i],"16384 allocate");pattern(original[i],16384,static_cast<unsigned char>(i+1));}
    require(mapping_count==1,"16384 capacity15");
    for(unsigned i=0;i<7;++i)owner.deallocate(original[i]);
    void* extra[16];extra[0]=owner.allocate(16384);
    require(mapping_count==2,"16384 seven frees still below threshold8");
    owner.deallocate(original[7]);
    for(unsigned i=1;i<16;++i) {extra[i]=owner.allocate(16384);require(extra[i],"16384 refill");pattern(extra[i],16384,0x91);}
    require(mapping_count==2,"16384 eighth free reactivates");
    for(unsigned i=8;i<15;++i) {verify(original[i],16384,static_cast<unsigned char>(i+1));owner.deallocate(original[i]);}
    for(auto pointer:extra)owner.deallocate(pointer);
    std::printf("PASS 16384 capacity15 threshold8 maps=%zu\n",mapping_count);
}
int main(int argc,char** argv) {
    require(argc==2,"scenario argument");
    if(!std::strcmp(argv[1],"owner"))churn(7);
    else if(!std::strcmp(argv[1],"remote"))churn(0);
    else if(!std::strcmp(argv[1],"mixed3-4"))churn(3);
    else if(!std::strcmp(argv[1],"mixed4-3"))churn(4);
    else if(!std::strcmp(argv[1],"16384"))threshold16384();
    else require(false,"unknown scenario");
    finish();
}
