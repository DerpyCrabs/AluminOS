// Byte-identical native/Linux body; only headers, flags and log adapter differ.
#include <stddef.h>
#include <stdint.h>
#include <sys/mman.h>
#include <time.h>
#include <retention-log.h>
namespace {
struct Node { Node* next; };
volatile uintptr_t visible_pointer;
volatile uint64_t visible_checksum;
uint64_t random_word(uint64_t& r) { r^=r<<13;r^=r>>7;r^=r<<17;return r; }
bool now(uint64_t& n) {
 timespec t{};if(clock_gettime(CLOCK_MONOTONIC,&t))return false;
 if(t.tv_sec<0||t.tv_nsec<0||t.tv_nsec>=1000000000)return false;
 uint64_t s=static_cast<uint64_t>(t.tv_sec),f=static_cast<uint64_t>(t.tv_nsec);
 if(s>(UINT64_MAX-f)/1000000000)return false;n=s*1000000000+f;return true;
}
Node* at(unsigned char* base,size_t stride,size_t i) { return reinterpret_cast<Node*>(base+i*stride); }
// Volatile applies to the loaded pointer field. Each address depends on the
// previous load. No accumulator, clock, logging or allocator call in this loop.
__attribute__((noinline)) Node* chase(Node* p,size_t steps) {
 for(size_t i=0;i<steps;i++)p=*reinterpret_cast<Node* volatile*>(p);
 return p;
}
bool verify(unsigned char* base,size_t bytes,size_t stride,uint64_t& sum) {
 size_t count=bytes/stride;Node* p=at(base,stride,0);sum=1469598103934665603ULL;
 for(size_t i=0;i<count;i++) {
  uintptr_t address=reinterpret_cast<uintptr_t>(p),start=reinterpret_cast<uintptr_t>(base);
  if(address<start||address-start>=bytes||(address-start)%stride)return false;
  if(i&&p==at(base,stride,0))return false;
  sum=(sum^((address-start)/stride))*1099511628211ULL;
  p=*reinterpret_cast<Node* volatile*>(p);
 }
 return p==at(base,stride,0);
}
uint32_t cell(size_t bytes,size_t stride,uint64_t& last,uint64_t& total) {
 void* mapping=mmap(nullptr,bytes,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
 if(mapping==MAP_FAILED)return 1;
 auto* base=static_cast<unsigned char*>(mapping);
 auto finish=[&](uint32_t error){return munmap(mapping,bytes)?uint32_t(10):error;};
 if(reinterpret_cast<uintptr_t>(base)%4096)return finish(2);
 for(size_t i=0;i<bytes;i+=4096)static_cast<volatile unsigned char*>(mapping)[i]=0;
 size_t count=bytes/stride;
 for(size_t i=0;i<count;i++)at(base,stride,i)->next=at(base,stride,i);
 // Sattolo's in-place shuffle (j strictly below i-1) creates one cycle,
 // rather than a general permutation that could contain disjoint cycles.
 uint64_t rng=0x7cb452cd31ULL;
 for(size_t i=count;i>1;i--) {
  size_t j=random_word(rng)%(i-1);Node* tmp=at(base,stride,i-1)->next;
  at(base,stride,i-1)->next=at(base,stride,j)->next;at(base,stride,j)->next=tmp;
 }
 uint64_t expected;if(!verify(base,bytes,stride,expected))return finish(3);
 size_t steps=((1048576+count-1)/count)*count;
 for(unsigned repeat=0;repeat<3;repeat++) {
  // Warm every node outside each envelope; this also warms all touched pages.
  Node* first=at(base,stride,0);
  if(chase(first,count)!=first)return finish(4);
  uint64_t start,end;if(!now(start)||start<last)return finish(5);
  Node* result=chase(first,steps);
  if(!now(end)||end<start)return finish(6);last=end;
  visible_pointer=reinterpret_cast<uintptr_t>(result);
  if(result!=first)return finish(7);
  uint64_t checksum;if(!verify(base,bytes,stride,checksum)||checksum!=expected)return finish(8);
  total=(total^checksum^steps)*1099511628211ULL;visible_checksum=total;
  uintptr_t address=reinterpret_cast<uintptr_t>(base);
  uintptr_t alignment=address&(~address+1);
  AluminosRetention12::Log row("AluminOS-libc-memory-latency SAMPLE");
  row.field("bytes",bytes);row.field("stride",stride);row.field("nodes",count);
  row.field("base",address);row.field("alignment",alignment);row.field("offset_2m",address%2097152);
  row.field("repeat",repeat);row.field("steps",steps);row.field("first_ns",start);
  row.field("final_ns",end);row.field("elapsed_ns",end-start);row.field("checksum",checksum);row.emit();
 }
 return finish(0);
}
}
extern "C" uint32_t aluminos_libc_memory_latency_probe() {
 AluminosRetention12::Log begin("AluminOS-libc-memory-latency BEGIN");begin.field("repeats",3);begin.field("min_steps",1048576);begin.emit();
 const size_t sizes[]={4096,65536,1048576,16777216,268435456};
 const size_t strides[]={64,4096};uint64_t last=0,total=1469598103934665603ULL;unsigned cells=0;
 for(size_t bytes:sizes)for(size_t stride:strides) {
  uint32_t error=cell(bytes,stride,last,total);
  if(error){AluminosRetention12::Log fail("AluminOS-libc-memory-latency FAIL");fail.field("cell",cells);fail.field("error",error);fail.emit();return 100+cells*16+error;}cells++;
 }
 AluminosRetention12::Log done("AluminOS-libc-memory-latency PASS");done.field("cells",cells);done.field("samples",cells*3);done.field("checksum",total);done.emit();return 0;
}
