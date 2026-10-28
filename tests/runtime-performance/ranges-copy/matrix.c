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
#define LEN (MAX+4*PAGE)
typedef void *(*fn)(void *,const void *,size_t);
extern void *aluminos_arm_copy_candidate(void*,const void*,size_t);
extern void *aluminos_arm_move_candidate(void*,const void*,size_t);
extern void *aluminos_arm_copy_ranges_candidate(void*,const void*,size_t);
extern void *aluminos_arm_move_ranges_candidate(void*,const void*,size_t);
static fn volatile funcs[3][2];
static const char *names[]={"scalar","ranges","glibc"};
static void check(int ok){if(!ok){fprintf(stderr,"FAIL\n");exit(2);}}
__attribute__((noinline)) static void *invoke(fn volatile *f,void*d,const void*s,size_t n){return (*f)(d,s,n);}
static uint64_t now(void){struct timespec t;check(!clock_gettime(CLOCK_MONOTONIC_RAW,&t));return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;}
static unsigned char pat(size_t i){return (unsigned char)((i*37)^(i>>7));}
static unsigned char *buffer(void){unsigned char*p=mmap(NULL,LEN+2*PAGE,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);check(p!=MAP_FAILED);check(!mprotect(p+PAGE,LEN,PROT_READ|PROT_WRITE));return p+PAGE;}
static void small(int impl,unsigned char*s,unsigned char*d){
 unsigned char original[1024],expected[1024];for(size_t i=0;i<1024;i++)original[i]=pat(i);
 for(size_t n=0;n<=256;n++)for(size_t a=0;a<16;a++){
  for(size_t b=0;b<16;b++){memcpy(s,original,1024);memset(d,0xa5,1024);memset(expected,0xa5,1024);for(size_t i=0;i<n;i++)expected[300+b+i]=original[300+a+i];check(invoke(&funcs[impl][0],d+300+b,s+300+a,n)==d+300+b);check(!memcmp(d,expected,1024)&&!memcmp(s,original,1024));}
  /* Every overlapping displacement, in both directions, at every source residue. */
  for(int delta=-(int)n;delta<=(int)n;delta++){size_t src=300+a,dst=(size_t)((int)src+delta);memcpy(d,original,1024);memcpy(expected,original,1024);for(size_t i=0;i<n;i++)expected[dst+i]=original[src+i];check(invoke(&funcs[impl][1],d+dst,d+src,n)==d+dst);check(!memcmp(d,expected,1024));}
 }
 fprintf(stderr,"%s small PASS sizes=0..256 alignments=16x16 overlap=all-displacements\n",names[impl]);
}
static void guards(int impl,unsigned char*s,unsigned char*d){
 size_t sizes[]={257,511,512,513,1023,1024,1025,4095,4096,4097,16384,65536,1048576,MAX};
 for(size_t k=0;k<271;k++){size_t n=k<257?k:sizes[k-257];
  for(int se=0;se<2;se++)for(int de=0;de<2;de++){size_t so=se?LEN-n:0,off=de?LEN-n:0;for(size_t i=0;i<n;i++)s[so+i]=pat(i);memset(d,0xa5,LEN);for(int api=0;api<2;api++){check(invoke(&funcs[impl][api],d+off,s+so,n)==d+off);for(size_t i=0;i<n;i++)check(d[off+i]==pat(i)&&s[so+i]==pat(i));if(off)check(d[off-1]==0xa5);if(off+n<LEN)check(d[off+n]==0xa5);}}
  if(n>1)for(int end=0;end<2;end++)for(int dir=0;dir<2;dir++){size_t base=end?LEN-n-1:0,so=base+(dir?1:0),off=base+(dir?0:1);for(size_t i=0;i<n+1;i++)d[base+i]=pat(i);check(invoke(&funcs[impl][1],d+off,d+so,n)==d+off);for(size_t i=0;i<n;i++)check(d[off+i]==pat(i+(dir?1:0)));}
 }
 fprintf(stderr,"%s exact start/end guards PASS through 16MiB; overlap delta=1\n",names[impl]);
}
int main(int argc,char**argv){
 check(sysconf(_SC_PAGESIZE)==PAGE);funcs[0][0]=aluminos_arm_copy_candidate;funcs[0][1]=aluminos_arm_move_candidate;funcs[1][0]=aluminos_arm_copy_ranges_candidate;funcs[1][1]=aluminos_arm_move_ranges_candidate;
 void*lib=dlopen("libc.so.6",RTLD_NOW|RTLD_LOCAL);check(lib!=NULL);const char*apis[]={"memcpy","memmove"};for(int a=0;a<2;a++){void*p=dlsym(lib,apis[a]);check(p!=NULL);memcpy((void*)&funcs[2][a],&p,sizeof(p));Dl_info info;check(dladdr(p,&info));fprintf(stderr,"%s=%p library=%s symbol=%s\n",apis[a],p,info.dli_fname,info.dli_sname?info.dli_sname:"IFUNC");}
 unsigned char*s=buffer(),*d=buffer();for(int impl=0;impl<3;impl++){small(impl,s,d);guards(impl,s,d);}if(argc>1&&!strcmp(argv[1],"--check-only"))return 0;
 size_t sizes[]={0,1,2,3,4,7,8,15,16,17,31,32,33,63,64,65,95,96,97,127,128,129,255,256,257,511,512,513,1024,4096,16384,65536,1048576,MAX};
 const size_t offsets[][2]={{0,0},{1,0},{1,3},{15,1},{63,31}};
 puts("implementation,api,scenario,bytes,source_offset,destination_offset,iterations,trial,ns");
 for(size_t k=0;k<sizeof(sizes)/sizeof(*sizes);k++)for(int a=0;a<2;a++)for(int scenario=0;scenario<(a?7:5);scenario++){
 size_t n=sizes[k],so=PAGE+(scenario<5?offsets[scenario][0]:3),off=PAGE+(scenario<5?offsets[scenario][1]:3);int overlap=scenario>=5;if(overlap){so=PAGE+3+(scenario==6?17:0);off=PAGE+3+(scenario==5?17:0);}size_t iters=n?MAX/n:4096;if(iters>4096)iters=4096;if(iters<1)iters=1;
 size_t span=n+2*PAGE;for(int t=-3;t<21;t++)for(int order=0;order<3;order++){int impl=(order+t+3)%3;for(size_t i=0;i<span;i++){s[i]=pat(i);d[i]=0xa5;}unsigned char*src=overlap?d:s;/* Repeated overlap uses identical bytes to avoid evolving contents. */if(overlap)memset(d,0x37,span);
 void*ret=NULL;uint64_t start=now();for(size_t i=0;i<iters;i++)ret=invoke(&funcs[impl][a],d+off,src+so,n);uint64_t elapsed=now()-start;
 check(ret==d+off);for(size_t i=0;i<span;i++){check(s[i]==pat(i));unsigned char want=overlap?0x37:((i>=off&&i<off+n)?pat(so+i-off):0xa5);check(d[i]==want);}printf("%s,%s,%d,%zu,%zu,%zu,%zu,%d,%llu\n",names[impl],apis[a],scenario,n,so-PAGE,off-PAGE,iters,t,(unsigned long long)elapsed);
 }}
 fprintf(stderr,"matrix PASS\n");
 return 0;
}
