#define _GNU_SOURCE
#include <sys/mman.h>
#include <time.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <errno.h>
#include <sys/resource.h>
static void metadata(const char*stage){struct rusage r;getrusage(RUSAGE_SELF,&r);FILE*f=fopen("/proc/self/maps","r");int lines=0,c;while((c=fgetc(f))!=EOF)if(c=='\n')lines++;fclose(f);fprintf(stderr,"%s maps=%d minor=%ld major=%ld maxrss_kib=%ld\n",stage,lines,r.ru_minflt,r.ru_majflt,r.ru_maxrss);}
static size_t page;
static uint64_t now(void){struct timespec t; if(clock_gettime(CLOCK_MONOTONIC_RAW,&t))abort();return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;}
static void check(int ok){if(!ok){perror("mapping invariant");exit(1);}}
static void *reserve(size_t n){void*p=mmap(0,n,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);check(p!=MAP_FAILED && (uintptr_t)p%page==0);return p;}
static void touch(void*p,size_t n){volatile unsigned char*q=p;for(size_t j=0;j<n;j+=page){check(q[j]==0);q[j]=0;}}
static void full_touch(void*p,size_t n){volatile unsigned char*q=p;for(size_t j=0;j<n;j++)q[j]=0;for(size_t j=0;j<n;j++)check(q[j]==0);}
static void verify(void*p,size_t n){volatile unsigned char*q=p;for(size_t j=0;j<n;j+=page){check(q[j]==0);q[j]=0xa5;check(q[j]==0xa5);q[j]=0;}}
static void emit(size_t size,int live,int trial,const char*op,uint64_t elapsed){if(trial>=0)printf("%zu,%d,%d,%s,%llu\n",size,live,trial,op,(unsigned long long)elapsed);}
int main(int argc,char**argv){(void)argv;int separated=argc>1;metadata("start");page=sysconf(_SC_PAGESIZE);check(page==4096);size_t sizes[]={4096,65536,1048576,16777216};int lives[]={1,64,512};puts("bytes,live,trial,operation,ns");for(int s=0;s<4;s++)for(int l=0;l<3;l++){void*bg[511];for(int i=0;i<lives[l]-1;i++){bg[i]=reserve(separated?2*page:page);if(separated)check(!mprotect((char*)bg[i]+page,page,PROT_NONE));touch(bg[i],page);}fprintf(stderr,"cell bytes=%zu live=%d separated=%d\n",sizes[s],lives[l],separated);metadata("background_ready");for(int t=-3;t<21;t++){uint64_t a=now();void*p=reserve(sizes[s]);uint64_t b=now();emit(sizes[s],lives[l],t,"reserve",b-a);a=now();touch(p,sizes[s]);b=now();emit(sizes[s],lives[l],t,"materialize",b-a);verify(p,sizes[s]);a=now();check(!mprotect(p,sizes[s],PROT_READ));b=now();emit(sizes[s],lives[l],t,"protect_ro",b-a);volatile unsigned char*q=p;check(q[0]==0);a=now();check(!mprotect(p,sizes[s],PROT_READ|PROT_WRITE));b=now();emit(sizes[s],lives[l],t,"protect_rw",b-a);verify(p,sizes[s]);a=now();check(!munmap(p,sizes[s]));b=now();emit(sizes[s],lives[l],t,"release",b-a);a=now();p=reserve(sizes[s]);touch(p,sizes[s]);check(!munmap(p,sizes[s]));b=now();emit(sizes[s],lives[l],t,"allocate_materialize_release",b-a);a=now();p=reserve(sizes[s]);full_touch(p,sizes[s]);check(!munmap(p,sizes[s]));b=now();emit(sizes[s],lives[l],t,"allocate_full_zero_verify_release",b-a);}for(int i=0;i<lives[l]-1;i++){verify(bg[i],page);check(!munmap(bg[i],separated?2*page:page));}}metadata("end");return 0;}
