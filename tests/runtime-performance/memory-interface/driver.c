#define _GNU_SOURCE
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
void *copy16(void*,const void*);void *move16(void*,const void*);void *fill16(void*);
void *c_copy16(void*,const void*);void *c_move16(void*,const void*);void *c_fill16(void*);
void *copy_dynamic(void*,const void*,size_t);void *move_dynamic(void*,const void*,size_t);
void *fill_dynamic(void*,int,size_t);
typedef void*(*Copy)(void*,const void*,size_t);typedef void*(*Fill)(void*,int,size_t);
Copy copy_address(void);Copy move_address(void);Fill fill_address(void);
int main(void) {
    assert(sysconf(_SC_PAGESIZE)==4096);
    unsigned char *a=mmap(NULL,12288,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
    unsigned char *b=mmap(NULL,12288,PROT_NONE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0);
    assert(a!=MAP_FAILED&&b!=MAP_FAILED);assert(!mprotect(a+4096,4096,PROT_READ|PROT_WRITE));assert(!mprotect(b+4096,4096,PROT_READ|PROT_WRITE));
    a+=4096;b+=4096;
    assert(copy_address()==memcpy&&move_address()==memmove&&fill_address()==memset);
    size_t sizes[]={0,1,2,3,7,8,15,16,17,31,32,33,63,64,65,127,128,129,255,256,257,4095,4096};
    for(unsigned k=0;k<sizeof(sizes)/sizeof(sizes[0]);++k)for(unsigned end=0;end<2;++end){
        size_t n=sizes[k];unsigned char *dst=end?a+4096-n:a,*src=end?b+4096-n:b;
        for(size_t i=0;i<4096;++i){a[i]=0x7d;b[i]=(unsigned char)(i*17+3);}
        assert(copy_dynamic(dst,src,n)==dst);for(size_t i=0;i<n;++i)assert(dst[i]==src[i]);
        assert(fill_dynamic(dst,0x123,n)==dst);for(size_t i=0;i<n;++i)assert(dst[i]==0x23);
        if(n==16){
            assert(copy16(dst,src)==dst&&c_copy16(dst,src)==dst);for(size_t i=0;i<n;++i)assert(dst[i]==src[i]);
            assert(fill16(dst)==dst&&c_fill16(dst)==dst);for(size_t i=0;i<n;++i)assert(dst[i]==0x23);
        }
    }
    unsigned char expected[160];
    for(int delta=-32;delta<=32;++delta)for(size_t n=0;n<=64;++n){
        for(size_t i=0;i<160;++i)a[i]=expected[i]=(unsigned char)(i*7);
        unsigned from=48,to=(unsigned)(48+delta);
        if(to>from){for(size_t i=n;i>0;--i)expected[to+i-1]=expected[from+i-1];}
        else {for(size_t i=0;i<n;++i)expected[to+i]=expected[from+i];}
        assert(move_dynamic(a+to,a+from,n)==a+to);for(size_t i=0;i<160;++i)assert(a[i]==expected[i]);
        if(n==16){
            for(size_t i=0;i<160;++i)a[i]=(unsigned char)(i*7);
            assert(move16(a+to,a+from)==a+to);for(size_t i=0;i<160;++i)assert(a[i]==expected[i]);
            for(size_t i=0;i<160;++i)a[i]=(unsigned char)(i*7);
            assert(c_move16(a+to,a+from)==a+to);for(size_t i=0;i<160;++i)assert(a[i]==expected[i]);
        }
    }
    assert(!munmap(a-4096,12288)&&!munmap(b-4096,12288));
    puts("PASS: C/C++ ABI addresses, guarded endpoints, zero length, return pointers, fill truncation, overlap offsets -32..32 lengths 0..64");
}
