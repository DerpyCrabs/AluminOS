#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#define MAX (16u*1024u*1024u)
#define PAGE 4096u
#define LEN (MAX+2u*PAGE)
#define CHECK 32768u
#define CANARY 0x6d
typedef void *(*fill_fn)(void *,int,size_t);
static void check(int ok){if(!ok){fprintf(stderr,"verification failed\n");exit(2);}}
static uint64_t now(void){struct timespec t;check(!clock_gettime(CLOCK_MONOTONIC_RAW,&t));return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;}
__attribute__((noinline)) static void *invoke(fill_fn volatile *f,void *d,int value,size_t n){return (*f)(d,value,n);}
static void check_range(const unsigned char *d,size_t len,size_t start,size_t n,int value){for(size_t i=0;i<start;i++)check(d[i]==CANARY);for(size_t i=start;i<start+n;i++)check(d[i]==(unsigned char)value);for(size_t i=start+n;i<len;i++)check(d[i]==CANARY);}
int main(int argc,char **argv){
 check(sysconf(_SC_PAGESIZE)==PAGE);void *lib=dlopen("libc.so.6",RTLD_NOW|RTLD_LOCAL);check(lib!=NULL);void *p=dlsym(lib,"memset");check(p!=NULL);fill_fn volatile f;memcpy((void *)&f,&p,sizeof(p));Dl_info info;check(dladdr(p,&info));fprintf(stderr,"symbol=memset address=%p library=%s resolved_symbol=%s\n",p,info.dli_fname,info.dli_sname?info.dli_sname:"<IFUNC implementation>");
 unsigned char *mapping=mmap(NULL,LEN+2*PAGE,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);check(mapping!=MAP_FAILED);unsigned char *d=mapping+PAGE;check(!mprotect(d,LEN,PROT_READ|PROT_WRITE));
 size_t lengths[267],count=0;for(size_t n=0;n<=256;n++)lengths[count++]=n;size_t extra[]={511,512,513,1023,1024,1025,4095,4096,4097,16384};for(size_t i=0;i<10;i++)lengths[count++]=extra[i];int values[]={0,0xa5,0x1ff};
 for(size_t k=0;k<count;k++)for(size_t off=0;off<16;off++)for(size_t end=0;end<2;end++)for(size_t v=0;v<3;v++){
  size_t n=lengths[k],start=end?CHECK-n-off:off;unsigned char *window=end?d+LEN-CHECK:d;memset(window,CANARY,CHECK);check(invoke(&f,window+start,values[v],n)==window+start);check_range(window,CHECK,start,n,values[v]);
 }
 fprintf(stderr,"correctness PASS guard-pages=true c_int-truncation=true\n");if(argc==2&&!strcmp(argv[1],"--check-only"))return 0;
 puts("benchmark,implementation,bytes,destination_offset,value,iterations,trial,ns");size_t sizes[]={64,256,4096,65536,1048576,MAX},offsets[]={0,1,3};
 for(size_t k=0;k<6;k++){size_t n=sizes[k],iters=MAX/n;if(iters>4096)iters=4096;for(size_t o=0;o<3;o++)for(size_t v=0;v<2;v++)for(int t=-3;t<21;t++){
  size_t off=PAGE+offsets[o];memset(d,CANARY,LEN);void *returned=NULL;uint64_t start=now();for(size_t i=0;i<iters;i++)returned=invoke(&f,d+off,values[v],n);uint64_t ns=now()-start;check(returned==d+off);check_range(d,LEN,off,n,values[v]);printf("memory-fill-v1,memset,%zu,%zu,%d,%zu,%d,%llu\n",n,offsets[o],values[v],iters,t,(unsigned long long)ns);
 }}fprintf(stderr,"memory-fill PASS\n");return 0;
}
