// Build ONLY using actual allocator.cpp CDB flags, headers, retention-log.h.
#include <mlibc/allocator.hpp>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include <retention-log.h>
namespace {
constexpr size_t pairs=1024;
struct Object {void*p;size_t size;unsigned char tag;bool replaced;};
using Allocate=void*(*)(void*,size_t);using Release=void(*)(void*,void*);
__attribute__((noinline)) void* exported_allocate(void*,size_t n){return malloc(n);}
__attribute__((noinline)) void exported_release(void*,void*p){free(p);}
__attribute__((noinline)) void* direct_allocate(void*pool,size_t n){return static_cast<MemoryPool*>(pool)->allocate(n);}
__attribute__((noinline)) void direct_release(void*pool,void*p){static_cast<MemoryPool*>(pool)->deallocate(p);}
Allocate volatile allocate;Release volatile release;
uint64_t random_word(uint64_t&r){r^=r<<13;r^=r>>7;r^=r<<17;return r;}
bool now(uint64_t&n){timespec t{};if(clock_gettime(CLOCK_MONOTONIC,&t))return false;n=uint64_t(t.tv_sec)*1000000000+t.tv_nsec;return true;}
void touch(Object&o){auto*p=static_cast<volatile unsigned char*>(o.p);for(size_t j=0;j<o.size;j+=64)p[j]=o.tag;}
int compare(const void*a,const void*b){auto x=*static_cast<const uintptr_t*>(a),y=*static_cast<const uintptr_t*>(b);return (x>y)-(x<y);}
// Verify unchanged objects in full. Allocator ownership of freed payload means
// replaced objects have no content contract unless this harness wrote them.
bool verify(Object*objects,size_t live,bool inside,uint64_t&sum){
 for(size_t i=0;i<live;i++){auto&o=objects[i];auto*p=static_cast<volatile unsigned char*>(o.p);
  if(!o.replaced){for(size_t j=0;j<o.size;j++)if(p[j]!=o.tag)return false;}
  else if(inside){for(size_t j=0;j<o.size;j+=64)if(p[j]!=o.tag)return false;}
  sum=(sum^uint64_t(o.tag)^o.size)*1099511628211ULL;
 }return true;
}
uint32_t cell(unsigned mode,size_t mib,bool burst,bool inside,void*pool,uint64_t&checksum){
 const size_t sizes[]={64,128,256,512,1024,2048,4096,8192,16384,32768};
 uint64_t rng=0x7cb452cd31;size_t live=0,bytes=0;
 while(bytes<mib*1024*1024){bytes+=sizes[random_word(rng)%10];live++;}
 auto*objects=static_cast<Object*>(calloc(live,sizeof(Object)));
 auto*order=static_cast<unsigned*>(malloc(live*sizeof(unsigned)));
 auto*addresses=static_cast<uintptr_t*>(malloc(live*sizeof(uintptr_t)));
 auto*trace=static_cast<unsigned*>(malloc(pairs*sizeof(unsigned)));
 if(!objects||!order||!addresses||!trace){free(objects);free(order);free(addresses);free(trace);return 1;}
 uint32_t error=0;size_t initialized=0;
 allocate=mode?direct_allocate:exported_allocate;release=mode?direct_release:exported_release;
 rng=0x7cb452cd31;
 for(size_t i=0;i<live;i++){auto&o=objects[i];o.size=sizes[random_word(rng)%10];o.tag=i%251;o.p=allocate(pool,o.size);if(!o.p){error=2;break;}initialized++;memset(o.p,o.tag,o.size);order[i]=i;}
 auto cleanup=[&]{for(size_t i=0;i<initialized;i++)if(objects[i].p)release(pool,objects[i].p);free(objects);free(order);free(addresses);free(trace);};
 if(error){cleanup();return error;}
 for(size_t i=live;i>1;i--){size_t j=random_word(rng)%i;auto t=order[i-1];order[i-1]=order[j];order[j]=t;}
 size_t usable=live/64*64;if(!usable){cleanup();return 3;}
 for(size_t i=0;i<pairs;i++)trace[i]=burst?order[i%usable]:random_word(rng)%live;
 auto ownership=[&]{for(size_t i=0;i<live;i++){if(!objects[i].p||(reinterpret_cast<uintptr_t>(objects[i].p)&7))return false;addresses[i]=reinterpret_cast<uintptr_t>(objects[i].p);}qsort(addresses,live,sizeof(uintptr_t),compare);for(size_t i=1;i<live;i++)if(addresses[i]==addresses[i-1])return false;return true;};
 if(!ownership()||!verify(objects,live,inside,checksum)){cleanup();return 4;}
 auto replay=[&]{for(size_t i=0;i<pairs;){size_t batch=burst?64:1;
  for(size_t j=0;j<batch;j++){auto&o=objects[trace[i+j]];release(pool,o.p);o.p=nullptr;}
  for(size_t j=0;j<batch;j++){auto&o=objects[trace[i+j]];o.p=allocate(pool,o.size);o.replaced=true;if(!o.p)return false;if(inside)touch(o);}i+=batch;}return true;};
 // Explicit warmup. Reset full expected contents after warmup, outside timing.
 if(!replay()){cleanup();return 5;}
 for(size_t i=0;i<live;i++){memset(objects[i].p,objects[i].tag,objects[i].size);objects[i].replaced=false;}
 for(unsigned rep=0;rep<3;rep++){
  // Physical touch of complete live set, including allocator-only control.
  for(size_t i=0;i<live;i++)touch(objects[i]);
  uint64_t start,end;if(!now(start)){error=6;break;}bool ok=replay();if(!now(end)){error=7;break;}if(!ok){error=8;break;}
  if(!ownership()||!verify(objects,live,inside,checksum)){error=9;break;}
  AluminosRetention12::Log row("AluminOS-libc-working-set SAMPLE");row.field("mode",mode);row.field("mib",mib);row.field("live",live);row.field("bytes",bytes);row.field("burst",burst);row.field("inside",inside);row.field("repeat",rep);row.field("pairs",pairs);row.field("ns",end-start);row.emit();
  // Replaced payload has no preservation contract until initialized again.
  for(size_t i=0;i<live;i++)if(objects[i].replaced){memset(objects[i].p,objects[i].tag,objects[i].size);objects[i].replaced=false;}
 }
 if(!error&&(!ownership()||!verify(objects,live,inside,checksum)))error=10;
 cleanup();return error;
}
}
extern "C" uint32_t aluminos_libc_working_set_smoke(){
 AluminosRetention12::Log begin("AluminOS-libc-working-set BEGIN");begin.field("pairs",pairs);begin.emit();
 void*pool=&getMemoryPool();uint64_t checksum=1469598103934665603ULL;unsigned cells=0;
 const size_t workloads[]={1,16,128,512};
 for(auto mib:workloads)for(unsigned burst=0;burst<2;burst++)for(unsigned inside=0;inside<2;inside++)for(unsigned mode=0;mode<2;mode++){
  uint32_t error=cell(mode,mib,burst,inside,pool,checksum);
  if(error){AluminosRetention12::Log fail("AluminOS-libc-working-set FAIL");fail.field("cell",cells);fail.field("error",error);fail.emit();return 100+cells*16+error;}cells++;
 }
 if(checksum!=14311496671761433851ULL){AluminosRetention12::Log fail("AluminOS-libc-working-set FAIL checksum");fail.field("checksum",checksum);fail.emit();return 900;}
 AluminosRetention12::Log done("AluminOS-libc-working-set PASS");done.field("cells",cells);done.field("checksum",checksum);done.emit();return 0;
}
