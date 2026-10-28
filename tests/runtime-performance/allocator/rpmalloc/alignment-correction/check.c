#include <rpmalloc.h>
#include <stdint.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
int main(void){
 if(rpmalloc_initialize(0))abort();
 for(size_t a=131072;a<=134217728;a*=2)for(size_t n=0;n<=513;n+=513){
  printf("alignment=%zu size=%zu\n",a,n);fflush(stdout);
  unsigned char*p=rpaligned_alloc(a,n);if(!p||(uintptr_t)p%a||rpmalloc_usable_size(p)<n)abort();
  memset(p,0x39,n);for(size_t i=0;i<n;i++)if(p[i]!=0x39)abort();
  rpfree(p);
 }
 rpmalloc_thread_finalize();rpmalloc_finalize();puts("PASS");
}
