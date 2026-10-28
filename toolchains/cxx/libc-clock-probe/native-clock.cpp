// Shared native/Linux diagnostic. All reports are raw, with no subtraction.
#include <stdint.h>
#include <stdlib.h>
#include <time.h>
#include <retention-log.h>
namespace {
constexpr size_t trials=256,max_calls=32768;
volatile uint64_t visible_checksum;
bool timestamp(const timespec&t,uint64_t&out){
 if(t.tv_sec<0||t.tv_nsec<0||t.tv_nsec>=1000000000)return false;
 uint64_t sec=static_cast<uint64_t>(t.tv_sec),nsec=static_cast<uint64_t>(t.tv_nsec);
 if(sec>(UINT64_MAX-nsec)/1000000000)return false;
 out=sec*1000000000+nsec;return true;
}
uint32_t run(){
 auto*samples=static_cast<timespec*>(malloc(max_calls*sizeof(timespec)));
 if(!samples)return 1;
 // Physically populate scratch before any clock envelopes (including Linux).
 auto*scratch=reinterpret_cast<volatile unsigned char*>(samples);
 for(size_t i=0;i<max_calls*sizeof(timespec);i+=64)scratch[i]=0;
 auto cleanup=[&](uint32_t status){free(samples);return status;};
 uint64_t checksum=1469598103934665603ULL,last=0;
 auto consume=[&](uint64_t t){checksum=(checksum^t)*1099511628211ULL;};
 AluminosRetention12::Log begin("AluminOS-libc-clock BEGIN");begin.field("trials",trials);begin.field("repeats",3);begin.field("max_calls",max_calls);begin.emit();
 // Store both timestamps before validation/logging. No logger in the pair run.
 for(size_t i=0;i<2*trials;i++)if(clock_gettime(CLOCK_MONOTONIC,&samples[i]))return cleanup(2);
 for(size_t i=0;i<trials;i++){
  uint64_t a,b;if(!timestamp(samples[2*i],a)||!timestamp(samples[2*i+1],b))return cleanup(3);
  if(a<last||b<a)return cleanup(4);last=b;consume(a);consume(b);
  AluminosRetention12::Log row("AluminOS-libc-clock PAIR");row.field("trial",i);row.field("first_ns",a);row.field("second_ns",b);row.field("delta_ns",b-a);row.emit();
 }
 const size_t calls[]={1,8,64,1024,32768};
 for(size_t count:calls)for(unsigned repeat=0;repeat<3;repeat++){
  timespec first{},final{};
  if(clock_gettime(CLOCK_MONOTONIC,&first))return cleanup(10);
  for(size_t i=0;i<count;i++)if(clock_gettime(CLOCK_MONOTONIC,&samples[i]))return cleanup(11);
  if(clock_gettime(CLOCK_MONOTONIC,&final))return cleanup(12);
  uint64_t a,b;if(!timestamp(first,a)||!timestamp(final,b))return cleanup(13);
  if(a<last||b<a)return cleanup(14);
  uint64_t previous=a;consume(a);
  for(size_t i=0;i<count;i++){uint64_t t;if(!timestamp(samples[i],t))return cleanup(15);if(t<previous||t>b)return cleanup(16);previous=t;consume(t);}
  last=b;consume(b);visible_checksum=checksum;
  AluminosRetention12::Log row("AluminOS-libc-clock LOOP");row.field("calls",count);row.field("repeat",repeat);row.field("envelope_calls",2);row.field("first_ns",a);row.field("final_ns",b);row.field("elapsed_ns",b-a);row.field("checksum",checksum);row.emit();
 }
 visible_checksum=checksum;free(samples);
 AluminosRetention12::Log done("AluminOS-libc-clock PASS");done.field("pairs",trials);done.field("loop_cells",15);done.field("checksum",checksum);done.emit();return 0;
}
}
extern "C" uint32_t aluminos_libc_clock_probe(){
 uint32_t status=run();if(status){AluminosRetention12::Log fail("AluminOS-libc-clock FAIL");fail.field("status",status);fail.emit();}return status;
}
