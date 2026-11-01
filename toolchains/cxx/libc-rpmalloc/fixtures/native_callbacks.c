/* Actual existing native.c callbacks, mocked typed services; no real page map. */
#define _GNU_SOURCE
#include <aluminos/runtime-v1.h>
#include <rpmalloc.h>
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
static rpmalloc_interface_t *calls;
static unsigned reserve_calls,eager_calls,commit_calls,release_calls,free_calls;
static size_t reserved_bytes,eager_bytes,committed_bytes;
static int map_error,commit_error;
extern void aluminos_rpmalloc_ensure_ready(void);
extern size_t aluminos_rpmalloc_probe(unsigned);
int rpmalloc_initialize_config(rpmalloc_interface_t *interface,rpmalloc_config_t *config){
    assert(config->page_size==4096);assert(config->disable_decommit==!EXPECT_RESERVE);calls=interface;return 0;
}
void aluminos_libc_v1_LibcPanic(void){abort();}
pid_t aluminos_libc_v1_GetPid(void){return 1;}
int aluminos_libc_v1_Sysconf(int name,long*out){assert(name==30);*out=4096;errno=EAGAIN;return 0;}
int aluminos_libc_v1_ClockGet(int clock,time_t*s,long*n){(void)clock;*s=0;*n=0;return 0;}
void aluminos_libc_v1_Yield(void){}
int aluminos_libc_v1_AnonReserve(size_t size,size_t alignment,void**out){
    ++reserve_calls;assert(alignment==268435456);if(map_error)return ENOMEM;
    reserved_bytes+=size;*out=(void*)(uintptr_t)0x40000000;return 0;
}
int aluminos_libc_v1_AnonAllocateAligned(size_t size,size_t alignment,void**out){
    ++eager_calls;assert(alignment==268435456);if(map_error)return ENOMEM;
    eager_bytes+=size;*out=(void*)(uintptr_t)0x40000000;return 0;
}
int aluminos_libc_v1_AnonCommit(void*p,size_t size){
    ++commit_calls;assert(p==(void*)(uintptr_t)0x40000000);if(commit_error)return ENOMEM;
    committed_bytes+=size;return 0;
}
int aluminos_libc_v1_AnonRelease(void*p,size_t size){assert(p==(void*)(uintptr_t)0x40000000&&size==268435456);++release_calls;return 0;}
int aluminos_libc_v1_AnonFree(void*p,size_t size){assert(p==(void*)(uintptr_t)0x40000000&&size==268435456);++free_calls;return 0;}
int main(void){
    errno=EDOM;aluminos_rpmalloc_ensure_ready();assert(errno==EDOM&&calls);
    aluminos_rpmalloc_ensure_ready();size_t offset=99,mapped=99;
    void*p=calls->memory_map(268435456,268435456,&offset,&mapped);
    assert(p==(void*)(uintptr_t)0x40000000&&offset==0&&mapped==268435456);
    assert(aluminos_rpmalloc_probe(0)==1&&aluminos_rpmalloc_probe(2)==268435456);
    if(EXPECT_RESERVE){
        assert(reserve_calls==1&&eager_calls==0&&reserved_bytes==268435456&&eager_bytes==0);
        assert(aluminos_rpmalloc_probe(4)==0);assert(calls->memory_commit(p,65536)==0);
        assert(committed_bytes==65536&&aluminos_rpmalloc_probe(4)==65536);
        commit_error=1;assert(calls->memory_commit(p,65536)==1);
        assert(committed_bytes==65536&&aluminos_rpmalloc_probe(4)==65536&&aluminos_rpmalloc_probe(5)==1);
    }else{
        assert(eager_calls==1&&reserve_calls==0&&eager_bytes==268435456);
        assert(aluminos_rpmalloc_probe(4)==268435456&&calls->memory_commit(p,65536)==1&&commit_calls==0);
    }
    assert(calls->memory_decommit(p,4096)==1);assert(free_calls==0&&release_calls==0);
    calls->memory_unmap(p,0,268435456);
    assert(release_calls==EXPECT_RESERVE&&free_calls==!EXPECT_RESERVE);
    assert(aluminos_rpmalloc_probe(1)==1&&aluminos_rpmalloc_probe(2)==0);
    map_error=1;offset=99;mapped=99;
    assert(!calls->memory_map(268435456,268435456,&offset,&mapped)&&offset==0&&mapped==0);
    assert(aluminos_rpmalloc_probe(0)==1&&aluminos_rpmalloc_probe(2)==0);
    printf("{\"reserve\":%d,\"reserved_bytes\":%zu,\"eager_bytes\":%zu,\"successful_commit_bytes\":%zu,\"errno_preserved\":true,\"failed_commit_not_counted\":true,\"exact_release\":true,\"decommit_refused\":true,\"scope\":\"mocked_service_callback_unit_not_guest_measurement\"}\n",EXPECT_RESERVE,reserved_bytes,eager_bytes,committed_bytes);
}
