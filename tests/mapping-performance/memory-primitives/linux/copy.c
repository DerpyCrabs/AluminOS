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
typedef void *(*copy_fn)(void *,const void *,size_t);
static void fail(const char *s) {perror(s);exit(1);}
static void check(int ok) {if(!ok){fprintf(stderr,"verification failed\n");exit(2);}}
static uint64_t now(void){struct timespec t;if(clock_gettime(CLOCK_MONOTONIC_RAW,&t))fail("clock");return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;}
/* Volatile function-pointer load and noinline boundary retain a real indirect call. */
__attribute__((noinline)) static void *invoke(copy_fn volatile *f,void *d,const void *s,size_t n){return (*f)(d,s,n);}
static unsigned char pattern(size_t i){return (unsigned char)((i*37)^(i>>7));}
static unsigned char *buffer(void){unsigned char *p=mmap(NULL,LEN+2*PAGE,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);if(p==MAP_FAILED)fail("mmap");if(mprotect(p+PAGE,LEN,PROT_READ|PROT_WRITE))fail("mprotect");return p+PAGE;}
static void correctness(copy_fn volatile *cp,copy_fn volatile *mv,unsigned char *s,unsigned char *d){
 unsigned char saved[8192],expected[8192];for(size_t i=0;i<8192;i++)saved[i]=pattern(i);
 size_t lengths[266];size_t count=0;for(size_t n=0;n<=256;n++)lengths[count++]=n;
 size_t extra[]={511,512,513,1023,1024,1025,4095,4096,4097};for(size_t i=0;i<9;i++)lengths[count++]=extra[i];
 for(size_t k=0;k<count;k++){size_t n=lengths[k];for(size_t so=0;so<16;so++){
  for(size_t off=0;off<16;off++){memcpy(s,saved,8192);memset(d,0xa5,8192);memset(expected,0xa5,8192);for(size_t i=0;i<n;i++)expected[32+off+i]=saved[32+so+i];check(invoke(cp,d+32+off,s+32+so,n)==d+32+off);check(!memcmp(d,expected,8192)&&!memcmp(s,saved,8192));}
  size_t delta[]={0,1,7,15,16,63};for(size_t j=0;j<6;j++)for(size_t dir=0;dir<2;dir++){size_t a=32+so+(dir?delta[j]:0),b=32+so+(dir?0:delta[j]);memcpy(d,saved,8192);memcpy(expected,saved,8192);for(size_t i=0;i<n;i++)expected[b+i]=saved[a+i];check(invoke(mv,d+b,d+a,n)==d+b);check(!memcmp(d,expected,8192));}
 }}
 for(size_t k=0;k<=count;k++){size_t n=k==count?16384:lengths[k];for(size_t end=0;end<2;end++){size_t off=end?LEN-n:0;memset(s+off,0x37,n);memset(d+off,0x92,n);check(invoke(cp,d+off,s+off,n)==d+off);for(size_t i=0;i<n;i++)check(d[off+i]==0x37);}}
 fprintf(stderr,"correctness PASS guard-pages=true\n");
}
int main(int argc,char **argv){
 check(sysconf(_SC_PAGESIZE)==PAGE);void *lib=dlopen("libc.so.6",RTLD_NOW|RTLD_LOCAL);if(!lib)fail("dlopen");
 copy_fn volatile f[2];const char *names[]={"memcpy","memmove"};
 for(size_t j=0;j<2;j++){void *p=dlsym(lib,names[j]);check(p!=NULL);memcpy((void *)&f[j],&p,sizeof(p));Dl_info info;check(dladdr(p,&info));fprintf(stderr,"symbol=%s address=%p library=%s resolved_symbol=%s\n",names[j],p,info.dli_fname,info.dli_sname?info.dli_sname:"<IFUNC implementation>");}
 unsigned char *s=buffer(),*d=buffer();correctness(&f[0],&f[1],s,d);if(argc==2&&!strcmp(argv[1],"--check-only"))return 0;
 for(size_t i=0;i<LEN;i++){s[i]=pattern(i);d[i]=0xa5;}
 puts("benchmark,implementation,bytes,source_offset,destination_offset,iterations,trial,ns");
 size_t sizes[]={64,256,4096,65536,1048576,MAX},offsets[][2]={{0,0},{1,0},{1,3}};
 for(size_t k=0;k<6;k++){size_t n=sizes[k],iters=MAX/n;if(iters>4096)iters=4096;for(size_t o=0;o<3;o++)for(size_t j=0;j<2;j++){
  size_t so=PAGE+offsets[o][0],off=PAGE+offsets[o][1];memset(d,0xa5,LEN);
  for(int t=-3;t<21;t++){void *returned=NULL;uint64_t start=now();for(size_t i=0;i<iters;i++)returned=invoke(&f[j],d+off,s+so,n);uint64_t ns=now()-start;
   check(returned==d+off);check(!memcmp(d+off,s+so,n));for(size_t i=0;i<off;i++)check(d[i]==0xa5);for(size_t i=off+n;i<LEN;i++)check(d[i]==0xa5);
   printf("memory-primitives-v1,%s,%zu,%zu,%zu,%zu,%d,%llu\n",names[j],n,offsets[o][0],offsets[o][1],iters,t,(unsigned long long)ns);
  }
 }}for(size_t i=0;i<LEN;i++)check(s[i]==pattern(i));fprintf(stderr,"memory-primitives PASS\n");return 0;
}
