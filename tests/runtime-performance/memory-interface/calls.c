#include <string.h>
void *c_copy16(void *d,const void*s) { return memcpy(d,s,16); }
void *c_move16(void *d,const void*s) { return memmove(d,s,16); }
void *c_fill16(void *d) { return memset(d,0x123,16); }
