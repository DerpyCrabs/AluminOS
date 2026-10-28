#include <stdint.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
_Atomic uint64_t ALUMINOS_COPY_PROFILE_ENABLED=0;
_Atomic uint64_t ALUMINOS_COPY_PROFILE_COUNTS[313];
extern void *aluminos_arm_copy_profile(void*,const void*,size_t);
static unsigned char data[131200],expected[131200];
static uint64_t counts[313];
static size_t bin(size_t n){if(n<=256)return n;size_t b=257;while(n>=512){n>>=1;b++;}return b;}
int main(void){
 for(unsigned enabled=0;enabled<2;enabled++){
  atomic_store(&ALUMINOS_COPY_PROFILE_ENABLED,enabled);
  for(size_t n=0;n<=65536;n=n<1024?n+1:n*2){
   for(int delta=-33;delta<=33;delta++){
    for(size_t i=0;i<sizeof(data);i++)data[i]=expected[i]=(unsigned char)(i*37+(i>>8));
    size_t src=64,dst=(size_t)(64+delta);
    memmove(expected+dst,expected+src,n);
    if(aluminos_arm_copy_profile(data+dst,data+src,n)!=data+dst||memcmp(data,expected,sizeof(data)))return 2;
    if(enabled)counts[bin(n)]++;
   }
  }
 }
 for(size_t i=0;i<313;i++)if(atomic_load(&ALUMINOS_COPY_PROFILE_COUNTS[i])!=counts[i])return 3;
 puts("PASS: enabled/disabled; exact bins; full arena; overlap +/-33; lengths 0..1024 and powers through 64KiB");
}
